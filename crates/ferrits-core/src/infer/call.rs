//! Pass A over a call: what `f(x)`, `new C(x)` and a builtin's static answer,
//! and the shape an options argument has to have.

use std::sync::Arc;
use super::*;

use crate::ty::ArgumentTypes;

type GenericOverloadSite<'a, 'b> =
    Option<(&'a CallExpression<'a>, &'b [Option<crate::infer::GenericMember<'a>>], Option<&'b Ty>)>;

/// What `api::Ret` is given: the call's argument types, whatever was written
/// in angle brackets, and the checker itself for the two rules that intern.
///
/// The borrow is why this exists rather than the rules taking `&mut Infer`
/// directly: the trait is the whole of what a type rule may reach for, and it
/// is a shorter list than the checker.
struct RetCtx<'x, 'a> {
    inf: &'x mut Infer<'a>,
    /// The member a rule is answering for, which is what a refusal names.
    /// Empty where no member is being called: a record or a listener.
    member: &'static str,
    args: Vec<Ty>,
    type_args: Vec<Ty>,
    /// The names written at the call, one per argument. Read from the source
    /// rather than from the types, because a literal is typed `string` unless
    /// something asked for the narrower type.
    names: Vec<Option<String>>,
    /// Every string-valued option each argument wrote, for a rule whose
    /// *result type* depends on one. `KeyObject.export` is why: `format:
    /// "pem"` answers a string and `format: "der"` answers a `Buffer`, and
    /// that is a question about what was written rather than about a type.
    opts: Vec<Vec<(String, String)>>,
    /// The fields of the object literal each argument wrote, where it wrote
    /// one under an assertion and `args` therefore holds what was asserted.
    literals: Vec<Option<Vec<Field>>>,
    /// What the method was called on. `void` where nothing was: a static and a
    /// module function have no receiver, and a rule that needs one says so.
    recv: Ty,
    /// What a `true` from each argument proves, where that argument is a
    /// function declaring a type predicate. Read from the source for the same
    /// reason the names are: which of three places carries the guard depends
    /// on how the function was written, not on its type.
    proves: Vec<Option<Ty>>,
    /// The call itself, for the one rule whose answer was computed before the
    /// typecheck ran: a statement prepared while compiling is filed under the
    /// `prepare` that wrote it.
    at: Option<(crate::loader::FileId, Span)>,
    /// Which `Intl` construction the receiver came from, where the receiver is
    /// one this can see. `resolvedOptions` is the only rule that reads it: the
    /// shape of the record it answers was decided by the options written at
    /// the construction, so the member has to reach back to that node.
    intl: Option<u32>,
    query_reads: Option<std::cell::Cell<bool>>,
}

enum UnionCallable {
    Method(String, Box<FnSig>),
    Field(Arc<crate::ty::FnTy>, bool),
}

impl RetCtx<'_, '_> {
    fn reads_call(&self) {
        if let Some(reads) = &self.query_reads { reads.set(true); }
    }
}

/// The string an object literal writes at `key`, where it writes a literal one.
///
/// Written out is the whole of it: an option that arrives as a value has
/// nothing behind it to read, and reading is the point. This is what both
/// `written_name` and a rule asking about any other option go through, so
/// there is one answer to "what did the call write here".
pub fn written_prop(e: &Expression<'_>, key: &str) -> Option<String> {
    let Expression::ObjectExpression(o) = e.without_parentheses() else { return None };
    o.properties.iter().find_map(|p| {
        let ObjectPropertyKind::ObjectProperty(p) = p else { return None };
        if p.key.static_name()? != key {
            return None;
        }
        let Expression::StringLiteral(s) = p.value.without_parentheses() else { return None };
        Some(s.value.as_str().to_string())
    })
}

/// Every string-valued option an object literal wrote, in the order written.
///
/// Collected once per argument rather than looked up per question, because a
/// rule may ask about any of them and the expression is not in hand by then.
pub(super) fn written_opts(e: &Expression<'_>) -> Vec<(String, String)> {
    let Expression::ObjectExpression(o) = e.without_parentheses() else { return Vec::new() };
    o.properties
        .iter()
        .filter_map(|p| {
            let ObjectPropertyKind::ObjectProperty(p) = p else { return None };
            let key = p.key.static_name()?.to_string();
            // A boolean is recorded as its own spelling. A rule reading one is
            // asking the same question as for a string -- which of a set was
            // written -- and `statSync(p, { throwIfNoEntry: false })` answers
            // `Stats | undefined` where the same call without it answers
            // `Stats`, so the result *is* that key.
            match p.value.without_parentheses() {
                Expression::StringLiteral(s) => Some((key, s.value.as_str().to_string())),
                Expression::BooleanLiteral(v) => {
                    Some((key, if v.value { "true".into() } else { "false".into() }))
                }
                _ => None,
            }
        })
        .collect()
}

/// The object literal an expression writes, under any parentheses, `as` and
/// `satisfies` around it.
///
/// An assertion changes what the argument's type says and not what the call
/// wrote, and a reader of options wants the second: `{ level: 9 } as object`
/// is still `{ level: 9 }` written out, with every option where the lowering
/// can read it.
pub fn written_object<'b, 'a>(e: &'b Expression<'a>) -> Option<&'b ObjectExpression<'a>> {
    match e {
        Expression::ParenthesizedExpression(p) => written_object(&p.expression),
        Expression::TSAsExpression(a) => written_object(&a.expression),
        Expression::TSSatisfiesExpression(s) => written_object(&s.expression),
        Expression::ObjectExpression(o) => Some(o),
        _ => None,
    }
}

/// The literal an expression stands for where the program settled it in a
/// `const`.
///
/// `algorithm` and `algorithm.name` over
/// `const algorithm = { name: "HMAC", hash: "SHA-256" }`, which is how Hono
/// writes the algorithm its cookies are signed with. Only an object of
/// literals, so the property built where the call is means what it meant
/// where it was written, and only one nothing can change: every use reads a
/// property or hands the object to `crypto.subtle`, which reads it. Anything
/// else is the expression itself.
pub fn settled<'a>(sem: &Semantic<'a>, e: &'a Expression<'a>) -> &'a Expression<'a> {
    let literal = |v: &Expression<'_>| {
        matches!(
            v.without_parentheses(),
            Expression::StringLiteral(_) | Expression::NumericLiteral(_) | Expression::BooleanLiteral(_)
        )
    };
    let object = |id: &IdentifierReference<'a>| -> Option<(&'a Expression<'a>, &'a ObjectExpression<'a>)> {
        let scoping = sem.scoping();
        let local = scoping.get_reference(id.reference_id.get()?).symbol_id()?;
        let declared = scoping.symbol_declaration(local);
        let nodes = sem.nodes();
        let oxc_ast::AstKind::VariableDeclarator(d) = nodes.kind(declared) else { return None };
        if !matches!(nodes.parent_kind(declared), oxc_ast::AstKind::VariableDeclaration(v) if v.kind == VariableDeclarationKind::Const) {
            return None;
        }
        let init = d.init.as_ref()?;
        let Expression::ObjectExpression(o) = init.without_parentheses() else { return None };
        let plain = o.properties.iter().all(|p| {
            matches!(p, ObjectPropertyKind::ObjectProperty(p)
                if !p.computed && !p.method && p.kind == PropertyKind::Init && literal(&p.value))
        });
        let unwritten = scoping.get_resolved_reference_ids(local).iter().all(|&r| {
            let reference = scoping.get_reference(r);
            if reference.is_write() {
                return false;
            }
            let at = reference.node_id();
            let parent = nodes.parent_id(at);
            match nodes.kind(parent) {
                oxc_ast::AstKind::StaticMemberExpression(member) => match nodes.parent_kind(parent) {
                    oxc_ast::AstKind::AssignmentExpression(a) => !a.left.span().contains_inclusive(member.span),
                    oxc_ast::AstKind::UpdateExpression(_)
                    | oxc_ast::AstKind::UnaryExpression(_)
                    | oxc_ast::AstKind::ArrayAssignmentTarget(_)
                    | oxc_ast::AstKind::ObjectAssignmentTarget(_)
                    | oxc_ast::AstKind::AssignmentTargetWithDefault(_)
                    | oxc_ast::AstKind::AssignmentTargetPropertyProperty(_)
                    | oxc_ast::AstKind::ForInStatement(_)
                    | oxc_ast::AstKind::ForOfStatement(_) => false,
                    _ => true,
                },
                oxc_ast::AstKind::CallExpression(_) => {
                    let call = nodes.ancestor_kinds(at).find_map(|k| match k {
                        oxc_ast::AstKind::CallExpression(c) => Some(c),
                        _ => None,
                    });
                    call.is_some_and(|c| matches!(&c.callee, Expression::StaticMemberExpression(m)
                        if matches!(&m.object, Expression::StaticMemberExpression(o) if o.property.name == "subtle")))
                }
                _ => false,
            }
        });
        (plain && unwritten).then_some((init, &**o))
    };
    match e.without_parentheses() {
        Expression::Identifier(id) => object(id).map_or(e, |(init, _)| init),
        Expression::StaticMemberExpression(m) => {
            let Expression::Identifier(id) = &m.object else { return e };
            let Some((_, o)) = object(id) else { return e };
            o.properties
                .iter()
                .find_map(|p| match p {
                    ObjectPropertyKind::ObjectProperty(p) if p.key.static_name().as_deref() == Some(m.property.name.as_str()) => {
                        Some(&p.value)
                    }
                    _ => None,
                })
                .unwrap_or(e)
        }
        _ => e,
    }
}

/// The name an expression writes: itself where it is a string, or its `name`
/// property where it is an object literal carrying one.
///
/// The lowering is what turns an algorithm's own options into the arguments
/// its helper takes, and this is the name it dispatches on.
pub fn written_name(e: &Expression<'_>) -> Option<String> {
    match e.without_parentheses() {
        Expression::StringLiteral(s) => Some(s.value.as_str().to_string()),
        other => written_prop(other, "name"),
    }
}

impl crate::api::Ret for RetCtx<'_, '_> {
    fn member(&self) -> &str { self.member }
    fn require_dynamic_prototypes(&self) { self.inf.a.dynamic_prototypes.store(true, std::sync::atomic::Ordering::Relaxed); }
    fn uses_view(&self, shape: u32) -> bool {
        self.inf.a.viewed.contains(&shape) || self.inf.viewed.borrow().contains(&shape)
    }
    fn compatible(&self, got: &Ty, want: &Ty) -> bool { self.inf.compatible(got, want) }
    fn message(&self, t: &Ty) -> Result<(), String> { self.inf.sendable(t) }
    fn cloned(&self, t: &Ty) { self.inf.cloned.borrow_mut().push(t.clone()); }
    fn published(&self, t: &Ty) -> Result<(), String> {
        self.inf.a.published.write().unwrap().insert(t.inner().clone());
        Ok(())
    }
    fn args(&self) -> &[Ty] {
        self.reads_call();
        &self.args
    }
    fn type_args(&self) -> &[Ty] {
        self.reads_call();
        &self.type_args
    }
    fn written_name(&self, n: usize) -> Option<String> {
        self.reads_call();
        self.names.get(n).cloned().flatten()
    }
    fn written_opt(&self, n: usize, key: &str) -> Option<String> {
        self.reads_call();
        let found = self.opts.get(n)?.iter().find(|(k, _)| k == key)?;
        Some(found.1.clone())
    }
    fn written_fields(&self, n: usize) -> Option<Vec<Field>> {
        self.reads_call();
        self.literals.get(n).cloned().flatten()
    }
    fn iterator_of(&self, class: &str) -> Option<Ty> {
        let a = &self.inf.a;
        let (sig, _) = a.iterator_method(class, true).or_else(|| a.iterator_method(class, false))?;
        Some(sig.call_result())
    }
    fn fields_of(&self, shape: u32) -> Vec<Field> {
        self.inf.a.shapes[shape as usize].fields.clone()
    }
    fn tagged_members(&self, t: &Ty) -> Option<Vec<Ty>> { self.inf.a.tagged_members(t) }
    fn buffer_source(&self, t: &Ty) -> bool { self.inf.a.buffer_source(t) }
    fn record_of_either(&self, t: &Ty) -> Option<Ty> {
        self.inf.a.record_of_either(&self.inf.a.tagged_members(t)?)
    }
    fn show(&self, t: &Ty) -> String { self.inf.a.show(t).to_string() }
    fn keys_of(&self, shape: u32) -> Vec<String> {
        self.inf.a.shapes[shape as usize].keys.clone()
    }
    fn has_class(&self, name: &str) -> bool {
        self.inf.a.classes.contains_key(name)
    }
    fn observe_class_properties(&mut self, name: &str) {
        self.inf.a.observed_class_properties.insert(name.to_string());
    }
    fn constructed(&mut self, class: &str) {
        self.inf.constructed(class);
    }
    fn intern_shape(&mut self, fields: Vec<Field>) -> u32 {
        self.inf.intern_shape(fields)
    }
    fn intern_record(&mut self, name: &str, fields: Vec<Field>) -> u32 {
        self.inf.intern_runtime_record(name, fields)
    }
    fn intern_spelled(&mut self, fields: Vec<Field>) -> u32 {
        self.inf.intern_spelled(fields)
    }
    fn intern_row(&mut self, fields: Vec<Field>) -> u32 {
        self.inf.intern_row(fields)
    }
    fn intern_sum(&mut self, members: Vec<Ty>) -> Ty {
        Ty::Sum(self.inf.intern_sum(members))
    }
    fn settled_union(&mut self, value: Ty) -> Ty {
        self.inf.settled_union(value)
    }
    fn recv(&self) -> &Ty {
        self.reads_call();
        &self.recv
    }
    fn wanted(&self) -> Option<Ty> {
        self.inf.call_wanted.clone()
    }
    fn proves(&self, n: usize) -> Option<Ty> {
        self.reads_call();
        self.proves.get(n).cloned().flatten()
    }
    fn sql_row(&mut self) -> Option<Ty> {
        self.reads_call();
        let (file, at) = self.at?;
        self.inf.sql_row_ty(file, at)
    }
    fn pg_row(&mut self) -> Option<Ty> {
        self.reads_call();
        let (file, at) = self.at?;
        self.inf.pg_row_ty(file, at)
    }
    fn intl_resolved(&mut self) -> Result<Ty, String> {
        self.reads_call();
        let Some(at) = self.intl else {
            return Err("`resolvedOptions` answers the options that were written at the \
                        construction, so the formatter has to be one this compiler can \
                        see: `new Intl.NumberFormat(...).resolvedOptions()`, or a `const` \
                        bound to the constructor. One arriving as a parameter or out of an \
                        array carries no options to report"
                .to_string());
        };
        if let Some(why) = &self.inf.a.intl_opts[at as usize].refusal {
            return Err(why.clone());
        }
        let fields = self.inf.a.intl_opts[at as usize]
            .entries
            .iter()
            .map(|(name, v)| Field {
                optional: false,
                name: name.clone(),
                ty: v.ty(),
                // A record laid out by the emitter and written by it too, so
                // every field is the eight bytes a `double` and a pointer both
                // are. A boolean is the one that is not, and it takes the same
                // representation `src/api/record.rs` pins for the same reason.
                repr: if v.ty() == Ty::Bool { crate::ty::Repr::Int } else { crate::ty::Repr::F64 },
            })
            .collect();
        Ok(Ty::Shape(self.inf.intern_shape(fields)))
    }
}
use super::decl::Flat;

impl<'a> Infer<'a> {
    /// A `new` of `class`, which makes it a receiver a call may dispatch to
    /// where the file it is written in runs at all.
    pub(super) fn constructed(&mut self, class: &str) {
        if self.evaluated.contains(&self.file) {
            self.a.instantiated.insert(class.to_string());
        }
    }

    /// What a step of a generator, an iterator or a reader answers: the
    /// discriminated `IteratorResult<T, R>` TypeScript declares, the variant
    /// whose `done` is `false` holding a `T` and the one whose `done` is `true`
    /// holding the `R` the sequence ended with. A generator here carries no
    /// return value, so `R` is `unknown` for one and `undefined` for a reader,
    /// whose `ReadableStreamReadResult` says so.
    pub(super) fn native_step_type(&mut self, value: &Ty, returned: Ty) -> Ty {
        let yielded = self.iterator_result_variant(value.clone(), false);
        let returned = self.iterator_result_variant(returned, true);
        let mut parts = UnionParts::default();
        self.collect_member(yielded, &mut parts);
        self.collect_member(returned, &mut parts);
        self.assemble_union(Span::default(), parts)
    }

    /// Every `Map` and `Set` type a value of this type can hold.
    fn json_collections(&self, t: &Ty, out: &mut Vec<Ty>, seen: &mut Vec<u32>) {
        match t.inner() {
            Ty::Map(..) | Ty::Set(_) => out.push(t.inner().clone()),
            Ty::Array(e) | Ty::Dict(e) => self.json_collections(e, out, seen),
            Ty::Tuple(items) => items.iter().for_each(|i| self.json_collections(i, out, seen)),
            Ty::Sum(i) => self.a.sums[*i as usize].members.clone().iter().for_each(|m| self.json_collections(m, out, seen)),
            Ty::Shape(i) if !seen.contains(i) => {
                seen.push(*i);
                for f in self.a.shapes[*i as usize].fields.clone() {
                    self.json_collections(&f.ty, out, seen);
                }
            }
            Ty::Class(c) => {
                for f in self.a.classes.get(c).map(|info| info.fields.clone()).unwrap_or_default() {
                    if !matches!(f.ty.inner(), Ty::Class(_)) {
                        self.json_collections(&f.ty, out, seen);
                    }
                }
            }
            _ => {}
        }
    }

    /// `JSON.stringify(value, replacer, space)`, checked at the call.
    ///
    /// The value's type is what decides whether this can be written at all, so
    /// the check is a walk over it rather than an assignability test. A
    /// replacer is a function or a list of names, and neither is built: what
    /// goes there is `null`, which is what a program writes anyway to reach
    /// the third argument.
    /// A call to a C function, checked against the C signature rather than
    /// against a `Ty::Fn`.
    ///
    /// It has to be the signature: `int32` and `float64` are both `number`
    /// here, and which of the two a parameter is decides the instruction. What
    /// the checker holds is the TypeScript type each C type crosses as, which
    /// is `bigint` for the two 64-bit widths and for a pointer, and `number`
    /// for everything else. That is node's own rule and not a choice here.
    fn tc_foreign_call(
        &mut self,
        c: &'a CallExpression<'a>,
        sig: &crate::ty::ForeignSig,
        span: Span,
    ) -> Ty {
        if c.arguments.len() != sig.params.len() {
            self.err(
                span,
                format!(
                    "`{}` takes {} argument(s) and was given {}",
                    sig.symbol,
                    sig.params.len(),
                    c.arguments.len()
                ),
            );
        }
        for (i, arg) in c.arguments.iter().enumerate() {
            let Some(e) = arg.as_expression() else {
                self.err(span, format!("`{}` takes values, not a spread", sig.symbol));
                continue;
            };
            let Some(ct) = sig.params.get(i) else {
                self.tc_expr(e, None);
                continue;
            };
            let want = ct.ts();
            let got = self.tc_expr(e, Some(&want));
            if !got.assignable_to(&want) {
                self.err(
                    e.span(),
                    format!(
                        "`{}` takes a `{}` at position {i}, which crosses as a {}, and \
                         this is a {}",
                        sig.symbol,
                        ct.name(),
                        self.a.show(&want),
                        self.a.show(&got)
                    ),
                );
            }
        }
        sig.ret.ts_ret()
    }

    /// `db.function(name[, options], fn)`, whose callback's own arity is what
    /// the registration declares.
    ///
    /// Node reads `fn.length` for that, which is the same question this asks
    /// of the parameter list in the source. It is an arm rather than a line
    /// because the signature depends on how many parameters were written: a
    /// table can spell one arity and this has to accept any of them, and the
    /// parameters themselves are the interned union a column value is, which a
    /// `'static` table cannot spell either.
    fn tc_sqlite_function(&mut self, c: &'a CallExpression<'a>, span: Span) -> Ty {
        match c.arguments.first().and_then(|a| a.as_expression()) {
            Some(e) => {
                let got = self.tc_expr(e, Some(&Ty::Str));
                if !matches!(got.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                    self.err(
                        e.span(),
                        format!("`function` takes a name; this is a {}", self.a.show(&got)),
                    );
                }
            }
            None => self.err(span, "`function` needs a name to register"),
        }
        let last = c.arguments.len().saturating_sub(1);
        if c.arguments.len() < 2 || c.arguments.len() > 3 {
            self.err(span, "`function` takes a name, its options and a function");
            return Ty::Void;
        }
        if c.arguments.len() == 3
            && let Some(e) = c.arguments.get(1).and_then(|a| a.as_expression())
        {
            self.check_flag_options(
                e,
                &["deterministic", "directOnly", "useBigIntArguments", "varargs"],
                "function",
            );
        }
        let Some(e) = c.arguments.get(last).and_then(|a| a.as_expression()) else {
            self.err(span, "`function` needs a function to register");
            return Ty::Void;
        };
        let Some(n) = self.written_arity(e) else {
            self.err(
                e.span(),
                "`function` takes a function written out at the call: its parameter \
                 list is what declares how many arguments sqlite will pass, which is \
                 what node reads `fn.length` for",
            );
            return Ty::Void;
        };
        if n > 8 {
            self.err(e.span(), "`function` registers at most eight parameters");
            return Ty::Void;
        }
        let cell = Ty::Sum(self.intern_sum(crate::api::sqlite::output_members()));
        let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![cell.clone(); n], cell.clone())));
        // The expectation types the parameters, and what comes back is checked
        // on its return rather than as a whole function type. A body answering
        // `number | null` is a perfectly good column value and is not the
        // five-member union the expectation names, so comparing the two
        // function types would refuse every callback that narrows.
        let got = self.tc_expr(e, Some(&want));
        let Ty::Fn(f) = got.inner().clone() else {
            self.err(
                e.span(),
                format!("`function` registers a function, and this is a {}", self.a.show(&got)),
            );
            return Ty::Void;
        };
        if !f.ret.assignable_to(&cell) {
            self.err(
                e.span(),
                format!(
                    "`function` answers a column value, which is \
                     `number | bigint | string | null | Uint8Array`, and this answers a {}",
                    self.a.show(&f.ret)
                ),
            );
        }
        Ty::Void
    }

    /// `lib.getFunctions(definitions)` and `lib.getFunction(name, signature)`,
    /// which are `dlopen`'s reading of a literal under two other names.
    ///
    /// The first answers a record of the symbols the call wrote and the second
    /// answers one of them, and neither is anything a `'static` table could
    /// spell: the field names are the program's and the field types are the C
    /// signatures beside them.
    fn tc_ffi_functions(&mut self, c: &'a CallExpression<'a>, span: Span, one: bool) -> Ty {
        let at = usize::from(one);
        if one {
            match c.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Str));
                    if !matches!(got.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                        self.err(
                            e.span(),
                            format!(
                                "`getFunction` takes a symbol name; this is a {}",
                                self.a.show(&got)
                            ),
                        );
                    }
                }
                None => self.err(span, "`getFunction` needs a symbol to resolve"),
            }
        }
        let what = if one { "getFunction" } else { "getFunctions" };
        let Some(defs) = c.arguments.get(at).and_then(|a| a.as_expression()) else {
            self.err(
                span,
                format!(
                    "`{what}` here needs its signature at the call: it is what makes a \
                     foreign call one instruction, and a symbol with none has nothing \
                     to resolve"
                ),
            );
            return Ty::Error;
        };
        if one {
            // One signature rather than an object of them, and the symbol is
            // the name written beside it.
            let Some(name) = c.arguments.first().and_then(|a| a.as_expression()) else {
                return Ty::Error;
            };
            let Expression::StringLiteral(sym) = name.without_parentheses() else {
                self.err(
                    name.span(),
                    "`getFunction` takes the symbol written out: it is the name the \
                     call is emitted against",
                );
                return Ty::Error;
            };
            return match crate::api::ffi::one_signature(sym.value.as_str(), defs) {
                Ok(sig) => Ty::Foreign(Arc::new(sig)),
                Err(why) => {
                    self.err(defs.span(), why);
                    Ty::Error
                }
            };
        }
        let sigs = match crate::api::ffi::definitions(defs) {
            Ok(s) => s,
            Err(why) => {
                self.err(defs.span(), why);
                return Ty::Error;
            }
        };
        if sigs.is_empty() {
            self.err(defs.span(), "`getFunctions` here needs at least one symbol");
            return Ty::Error;
        }
        let fields = sigs
            .into_iter()
            .map(|s| Field {
                optional: false,
                name: s.symbol.clone(),
                ty: Ty::Foreign(Arc::new(s)),
                repr: Repr::F64,
            })
            .collect();
        Ty::Shape(self.intern_shape(fields))
    }

    /// `lib.registerCallback(fn, signature)`, whose parameter types are C's
    /// and so are read from the literal rather than from the callback.
    ///
    /// The closure is typed against the signature: an `i32` parameter is a
    /// `number` here and an `i64` a `bigint`, which is the same mapping a
    /// foreign call uses in the other direction. What comes back is the
    /// address of a thunk, which is a `pointer` and so a `bigint`.
    fn tc_ffi_callback(&mut self, c: &'a CallExpression<'a>, span: Span) -> Ty {
        let Some((fnexpr, sig)) = crate::api::ffi::callback_parts(c) else {
            self.err(
                span,
                "`registerCallback` takes a function and its signature, in either \
                 order, and both written out at the call: the signature is what the \
                 thunk is emitted from",
            );
            return Ty::BigInt;
        };
        let sig = match sig {
            Some(e) => match crate::api::ffi::one_signature("callback", e) {
                Ok(sig) => sig,
                Err(why) => {
                    self.err(e.span(), why);
                    return Ty::BigInt;
                }
            },
            // Node's own default, which is `void ()`.
            None => crate::ty::ForeignSig {
                params: Vec::new(),
                ret: crate::ty::CType::Void,
                symbol: "callback".into(),
            },
        };
        if c.arguments.len() > 2 {
            self.err(span, "`registerCallback` takes a function and its signature");
        }
        let params: Vec<Ty> = sig.params.iter().map(|c| c.ts()).collect();
        let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(params, sig.ret.ts())));
        let got = self.tc_expr(fnexpr, Some(&want));
        if let Ty::Fn(f) = got.inner() {
            if f.params.len() != sig.params.len() {
                self.err(
                    fnexpr.span(),
                    format!(
                        "the signature declares {} parameter(s) and this function takes {}",
                        sig.params.len(),
                        f.params.len()
                    ),
                );
            }
            if sig.ret != crate::ty::CType::Void && !f.ret.assignable_to(&sig.ret.ts_ret()) {
                self.err(
                    fnexpr.span(),
                    format!(
                        "the signature answers a `{}`, which crosses as a {}, and this \
                         answers a {}",
                        sig.ret.name(),
                        self.a.show(&sig.ret.ts_ret()),
                        self.a.show(&f.ret)
                    ),
                );
            }
        }
        Ty::BigInt
    }

    /// `db.aggregate(name, options)`, whose accumulator is the program's own
    /// type and whose step's arity is its parameter list less that.
    ///
    /// `T` comes from `start`, which is node's own rule: `AggregateOptions<T>`
    /// infers it there and `step` and `result` are typed from it. That is what
    /// makes `(acc, v) => acc + v` compile, `T` being `number`; a column value
    /// in its place would refuse the addition and refuse every aggregate
    /// anyone writes.
    fn tc_sqlite_aggregate(&mut self, c: &'a CallExpression<'a>, span: Span) -> Ty {
        match c.arguments.first().and_then(|a| a.as_expression()) {
            Some(e) => {
                let got = self.tc_expr(e, Some(&Ty::Str));
                if !matches!(got.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                    self.err(
                        e.span(),
                        format!("`aggregate` takes a name; this is a {}", self.a.show(&got)),
                    );
                }
            }
            None => self.err(span, "`aggregate` needs a name to register"),
        }
        let Some(opts) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
            self.err(span, "`aggregate` needs its options: `start` and `step` at least");
            return Ty::Void;
        };
        let Expression::ObjectExpression(o) = opts.without_parentheses() else {
            self.err(
                opts.span(),
                "`aggregate` takes its options written out at the call, as \
                 `{ start: 0, step: (acc, v) => acc + v }`",
            );
            return Ty::Void;
        };
        let mut at: Vec<(String, &'a Expression<'a>)> = Vec::new();
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(opts.span(), "`aggregate` options take no spread");
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(opts.span(), "`aggregate` options take a plain name");
                continue;
            };
            at.push((name.to_string(), &p.value));
        }
        let find = |k: &str| at.iter().find(|(n, _)| n == k).map(|(_, e)| *e);
        for (name, _) in &at {
            const KNOWN: &[&str] = &[
                "start", "step", "result", "inverse", "deterministic", "directOnly",
                "useBigIntArguments", "varargs",
            ];
            if !KNOWN.contains(&name.as_str()) {
                self.err(opts.span(), format!("`aggregate` has no `{name}` option"));
            }
        }
        if let Some(e) = find("inverse") {
            self.err(
                e.span(),
                "`inverse` makes this a window function, which is \
                 `sqlite3_create_window_function` and is declared and not built here",
            );
        }
        let Some(start) = find("start") else {
            self.err(opts.span(), "`aggregate` needs a `start`");
            return Ty::Void;
        };
        // `start` is a value or a function answering one, and either way what
        // it settles is the accumulator's type.
        //
        // Unless the call wrote one. Node's declaration has two overloads and
        // the first takes `T` as the whole of `SQLInputValue`, so `tsc` reads
        // `start: 0` as a union rather than as a number and a program that
        // wants the narrower one writes `aggregate<number>`. Reading it here
        // is what keeps the two checkers agreeing about the same source.
        let started = self.tc_expr(start, None);
        let written = c
            .type_arguments
            .as_ref()
            .and_then(|t| t.params.first())
            .map(|t| self.resolve(t));
        let acc = match written {
            Some(t) => t,
            None => match started.inner() {
                Ty::Fn(f) if f.params.is_empty() => f.ret.clone(),
                Ty::Fn(_) => {
                    self.err(start.span(), "`start` as a function takes no arguments");
                    return Ty::Void;
                }
                other => other.clone(),
            },
        };
        if matches!(acc, Ty::Bool | Ty::BoolLit(_) | Ty::Void | Ty::Never) {
            self.err(
                start.span(),
                format!(
                    "an accumulator is a number or a value with an address, and this \
                     is a {}: it crosses into sqlite as one machine word and a \
                     `boolean` is neither",
                    self.a.show(&acc)
                ),
            );
            return Ty::Void;
        }
        let Some(step) = find("step") else {
            self.err(opts.span(), "`aggregate` needs a `step`");
            return Ty::Void;
        };
        let Some(n) = self.written_arity(step) else {
            self.err(
                step.span(),
                "`step` has to be written out at the call: its parameter list is what \
                 declares how many arguments sqlite will pass past the accumulator",
            );
            return Ty::Void;
        };
        if n == 0 || n > 5 {
            self.err(step.span(), "`step` takes an accumulator and up to four arguments");
            return Ty::Void;
        }
        let cell = Ty::Sum(self.intern_sum(crate::api::sqlite::output_members()));
        let mut params = vec![acc.clone()];
        params.extend(std::iter::repeat_n(cell.clone(), n - 1));
        let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(params, acc.clone())));
        let got = self.tc_expr(step, Some(&want));
        if let Ty::Fn(f) = got.inner()
            && !f.ret.assignable_to(&acc)
        {
            self.err(
                step.span(),
                format!(
                    "`step` answers the accumulator, which is a {}, and this \
                     answers a {}",
                    self.a.show(&acc),
                    self.a.show(&f.ret)
                ),
            );
        }
        if let Some(result) = find("result") {
            let want =
                Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![acc], cell.clone())));
            let got = self.tc_expr(result, Some(&want));
            if let Ty::Fn(f) = got.inner()
                && !f.ret.assignable_to(&cell)
            {
                self.err(
                    result.span(),
                    format!(
                        "`result` answers a column value, and this answers a {}",
                        self.a.show(&f.ret)
                    ),
                );
            }
        } else if !self.compatible(&acc, &cell) {
            self.err(
                opts.span(),
                format!(
                    "without a `result` the accumulator is the answer, and a {} is \
                     not a column value",
                    self.a.show(&acc)
                ),
            );
        }
        Ty::Void
    }

    /// How many parameters a function written at the call declares.
    ///
    /// `None` for anything that is not written out there, which is a function
    /// whose arity this cannot see and so a registration it cannot make.
    fn written_arity(&self, e: &'a Expression<'a>) -> Option<usize> {
        match e.without_parentheses() {
            Expression::ArrowFunctionExpression(a) => Some(a.params.items.len()),
            Expression::FunctionExpression(f) => Some(f.params.items.len()),
            _ => None,
        }
    }

    /// `dlopen(path, definitions)`, whose result is the definitions.
    ///
    /// `{ lib, functions }`, where `functions` is a record with one field per
    /// symbol the call named and each field's type is that symbol's C
    /// signature. Neither the field names nor the field types are anything a
    /// `'static` table could spell, which is why this is an arm rather than a
    /// line, and it is the same shape `new DatabaseSync` takes one file over.
    ///
    /// Reading the literal here is the whole of what `node:ffi` costs. A
    /// signature this cannot read is a compile error naming it: node builds
    /// one through libffi at every call instead and measures 15.19 ns against
    /// a C `dlsym` loop's 1.28, and there is nothing here to fall back to.
    fn tc_ffi_dlopen(&mut self, c: &'a CallExpression<'a>, span: Span) -> Ty {
        match c.arguments.first().and_then(|a| a.as_expression()) {
            Some(e) => {
                let got = self.tc_expr(e, Some(&Ty::Str));
                // `null` and not `undefined`. Node's own signature is
                // `string | null`, and a path read off `process.argv` without
                // being narrowed first is the shape that would otherwise
                // reach `dlopen` as a null pointer and open the running image
                // by accident.
                let ok = matches!(got.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Null)
                    && !got.nullish().is_some_and(|n| n.undef);
                if !ok {
                    self.err(
                        e.span(),
                        format!(
                            "`dlopen` takes a path or `null` for this image; this is a {}",
                            self.a.show(&got)
                        ),
                    );
                }
            }
            None => self.err(span, "`dlopen` needs a path, or `null` for this image"),
        }
        let Some(defs) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
            self.err(
                span,
                "`dlopen` here needs its definitions at the call: the signatures are \
                 what make a foreign call one instruction, and a handle with none \
                 has nothing to resolve",
            );
            return Ty::Error;
        };
        if c.arguments.len() > 2 {
            self.err(span, "`dlopen` takes a path and its definitions");
        }
        let sigs = match crate::api::ffi::definitions(defs) {
            Ok(s) => s,
            Err(why) => {
                self.err(defs.span(), why);
                return Ty::Error;
            }
        };
        if sigs.is_empty() {
            self.err(defs.span(), "`dlopen` here needs at least one symbol to resolve");
            return Ty::Error;
        }
        let fields = sigs
            .into_iter()
            .map(|s| Field {
                optional: false,
                name: s.symbol.clone(),
                ty: Ty::Foreign(Arc::new(s)),
                repr: Repr::F64,
            })
            .collect();
        let functions = Ty::Shape(self.intern_shape(fields));
        Ty::Shape(self.intern_shape(vec![
            Field { optional: false, name: "lib".into(), ty: Ty::Library, repr: Repr::F64 },
            Field { optional: false, name: "functions".into(), ty: functions, repr: Repr::F64 },
        ]))
    }

    fn json_stringify(&mut self, c: &'a CallExpression<'a>, span: Span, wanted: Option<&Ty>) -> Ty {
        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
            self.err(span, "`JSON.stringify` needs a value");
            return Ty::Str;
        };
        // `[]` with nothing to say what it holds is still `[]` as a document:
        // what an empty list's elements would have been writes nothing.
        let empty = Ty::Array(Arc::new(Ty::Unknown));
        let hint = matches!(e.without_parentheses(), Expression::ArrayExpression(a) if a.elements.is_empty()).then_some(&empty);
        let got = self.tc_expr(e, hint);
        // Only undefined suppresses the top-level document. Null has its own
        // runtime sentinel and serializes as the string "null". An `unknown`
        // may hold `undefined`, a function or a symbol, none of which has a
        // document either.
        // `tsc` types the call `string` whatever it is handed, so where the
        // answer goes somewhere `undefined` cannot, that one is a stop.
        let open = matches!(got.inner(), Ty::Unknown | Ty::Any)
            || matches!(got.inner(), Ty::Sum(i) if self.a.sums[*i as usize].members.contains(&Ty::Described));
        let takes_absent = wanted.is_none_or(|h| h.nullish().is_some_and(|n| n.undef) || matches!(h.inner(), Ty::Unknown | Ty::Any));
        let absent = got.nullish().is_some_and(|n| n.undef) || (open && takes_absent);
        let mut seen = Vec::new();
        if let Some(why) = self.json_unwritable(&got, &mut seen) {
            self.err(e.span(), why);
        }
        // A replacer is a function asked about every value, or the names an
        // object may keep: both are `tsc`'s two overloads, and `null` and
        // `undefined` are neither.
        if let Some(r) = c.arguments.get(1).and_then(|a| a.as_expression()) {
            let asked = crate::api::json::holder_callback();
            let hint = matches!(r, Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_)).then_some(&asked);
            if hint.is_some() {
                self.a.json_replacers.insert(r.node_id());
            }
            // A replacer is handed a `Map` or a `Set` as itself, which is what
            // lets it answer `[...value]` for one, so each the value can reach
            // is a type an `unknown` holds in this program.
            let mut reached = Vec::new();
            self.json_collections(&got, &mut reached, &mut Vec::new());
            reached.sort();
            reached.dedup();
            for t in &reached {
                self.compatible(t, &Ty::Unknown);
            }
            let outer = std::mem::replace(&mut self.json_kinds, hint.is_some().then_some(reached));
            let t = self.tc_expr(r, hint);
            self.json_kinds = outer;
            if !self.is_json_replacer_ty(&t) {
                self.err(r.span(), format!("a `JSON.stringify` replacer is a function or an array of names; this is a {}", self.a.show(&t)));
            }
        }
        if let Some(sp) = c.arguments.get(2).and_then(|a| a.as_expression()) {
            let t = self.tc_expr(sp, None);
            if !self.is_json_space_ty(&t) {
                self.err(
                    sp.span(),
                    format!("`JSON.stringify`'s spacing is a number or a string; this is a {}", self.a.show(&t)),
                );
            }
        }
        if c.arguments.len() > 3 {
            self.err(span, "`JSON.stringify` takes a value, a replacer and a spacing");
        }
        if absent { Ty::Str.opt() } else { Ty::Str }
    }

    /// Whether `t` is a valid `JSON.stringify` replacer argument: `null`,
    /// `undefined`, a function, an array or tuple of property names, `any`,
    /// `unknown`, narrowed `unknown` (`Described` or a sum carrying it),
    /// optional thereof, or a sum of those.
    fn is_json_replacer_ty(&self, t: &Ty) -> bool {
        let names = |e: &Ty| {
            matches!(
                e.inner(),
                Ty::Str
                    | Ty::StrLit(_)
                    | Ty::StrSet(_)
                    | Ty::Num
                    | Ty::NumSet(_)
                    | Ty::Sum(_)
                    | Ty::Any
                    | Ty::Unknown
            )
        };
        match t.inner() {
            Ty::Null
            | Ty::Undef
            | Ty::Void
            | Ty::Fn(_)
            | Ty::Any
            | Ty::Unknown
            | Ty::Described
            | Ty::Error => true,
            Ty::Array(e) => names(e),
            Ty::Tuple(items) => items.iter().all(names),
            Ty::Sum(_) => self.a.tagged_members(t.inner()).is_some_and(|ms| {
                !ms.is_empty()
                    && (ms.contains(&Ty::Described)
                        || ms.iter().all(|m| self.is_json_replacer_ty(m)))
            }),
            _ => false,
        }
    }

    /// Whether `t` is a valid `JSON.stringify` spacing argument: a number,
    /// string, `undefined`, `null`, optional thereof, or a sum of those.
    fn is_json_space_ty(&self, t: &Ty) -> bool {
        match t.inner() {
            Ty::Num
            | Ty::NumSet(_)
            | Ty::Str
            | Ty::StrLit(_)
            | Ty::StrSet(_)
            | Ty::Undef
            | Ty::Null
            | Ty::Void
            | Ty::Error => true,
            Ty::Sum(_) => self.a.tagged_members(t.inner()).is_some_and(|ms| {
                !ms.is_empty() && ms.iter().all(|m| self.is_json_space_ty(m))
            }),
            _ => false,
        }
    }

    /// Whether `ty` is a valid `Intl.LocalesArgument | undefined`: a locale tag
    /// string, `Intl.Locale`, `undefined`, an array/tuple of those, or a sum
    /// whose members all satisfy this.
    fn is_intl_locales_arg(&self, ty: &Ty) -> bool {
        match ty.inner() {
            Ty::Str
            | Ty::StrLit(_)
            | Ty::StrSet(_)
            | Ty::Locale
            | Ty::Undef
            | Ty::Void
            | Ty::Error => true,
            Ty::Array(elem) => self.is_intl_locales_arg(elem),
            Ty::ArrayMin(arr, _) => self.is_intl_locales_arg(arr),
            Ty::Tuple(items) => items.iter().all(|it| self.is_intl_locales_arg(it)),
            Ty::Sum(_) => self.a.tagged_members(ty.inner()).is_some_and(|ms| {
                !ms.is_empty() && ms.iter().all(|m| self.is_intl_locales_arg(m))
            }),
            _ => false,
        }
    }

    /// Extract a `Map<K, V>` or `Set<T>` target type from a contextual hint,
    /// including `ReadonlyMap`/`ReadonlySet`/structural interfaces with `set`,
    /// `get`, `add`, `has`, or `values`, and sums containing one.
    fn map_or_set_from_hint(&self, cname: &str, hint: Option<&Ty>) -> Option<Ty> {
        let hint = hint?;
        let valid = |t: &Ty| !matches!(t.inner(), Ty::Error | Ty::Void);
        match hint.inner() {
            t @ Ty::Set(_) if cname == "Set" => Some(t.clone()),
            t @ Ty::Map(..) if cname == "Map" => Some(t.clone()),
            Ty::Iface(shape) | Ty::Shape(shape) => {
                let fields = &self.a.shapes[*shape as usize].fields;
                if cname == "Map" {
                    if let Some((k, v)) = fields.iter().find_map(|f| match (f.name.as_str(), f.ty.inner()) {
                        ("set", Ty::Fn(sig)) if sig.params.len() >= 2 => {
                            Some((sig.params[0].clone(), sig.params[1].clone()))
                        }
                        _ => None,
                    }) && valid(&k) && valid(&v)
                    {
                        return Some(Ty::Map(Arc::new(k), Arc::new(v)));
                    }
                    if let Some((k, v)) = fields.iter().find_map(|f| match (f.name.as_str(), f.ty.inner()) {
                        ("get", Ty::Fn(sig)) if !sig.params.is_empty() => {
                            Some((sig.params[0].clone(), sig.ret.inner().clone()))
                        }
                        _ => None,
                    }) && valid(&k) && valid(&v)
                    {
                        return Some(Ty::Map(Arc::new(k), Arc::new(v)));
                    }
                    None
                } else {
                    if let Some(e) = fields.iter().find_map(|f| match (f.name.as_str(), f.ty.inner()) {
                        ("add", Ty::Fn(sig)) if !sig.params.is_empty() => Some(sig.params[0].clone()),
                        _ => None,
                    }) && valid(&e)
                    {
                        return Some(Ty::Set(Arc::new(e)));
                    }
                    if let Some(e) = fields.iter().find_map(|f| match (f.name.as_str(), f.ty.inner()) {
                        ("has", Ty::Fn(sig)) if !sig.params.is_empty() => Some(sig.params[0].clone()),
                        _ => None,
                    }) && valid(&e)
                    {
                        return Some(Ty::Set(Arc::new(e)));
                    }
                    if let Some(e) = fields.iter().find_map(|f| match (f.name.as_str(), f.ty.inner()) {
                        ("values", Ty::Fn(sig)) => match sig.ret.inner() {
                            Ty::Iter(e) => Some((**e).clone()),
                            _ => None,
                        },
                        _ => None,
                    }) && valid(&e)
                    {
                        return Some(Ty::Set(Arc::new(e)));
                    }
                    None
                }
            }
            Ty::Sum(_) => self
                .a
                .tagged_members(hint.inner())?
                .into_iter()
                .filter(|m| !matches!(m.inner(), Ty::Sum(_)))
                .find_map(|m| self.map_or_set_from_hint(cname, Some(&m))),
            _ => None,
        }
    }

    /// What a predicate callback proves about its first parameter, when it
    /// narrows `elem` to a type this compiler can convert `elem` into.
    fn find_predicate_ty(&mut self, cb: &'a Expression<'a>, elem: &Ty) -> Option<Ty> {
        let pred = self.callee_predicate(cb).or_else(|| match cb.without_parentheses() {
            Expression::ArrowFunctionExpression(f) => {
                self.predicate_of(f.return_type.as_deref(), &f.params)
            }
            Expression::FunctionExpression(f) => {
                self.predicate_of(f.return_type.as_deref(), &f.params)
            }
            Expression::Identifier(id) => {
                self.sym_of(id).and_then(|s| self.a.var_predicate.get(&s).cloned())
            }
            _ => None,
        })?;
        if pred.asserts || pred.bare || pred.param != 0 {
            return None;
        }
        let proved = pred.ty;
        if matches!(proved.inner(), Ty::Error | Ty::Never) || proved == *elem {
            return None;
        }
        if matches!(proved.inner(), Ty::Any | Ty::Unknown)
            && !matches!(elem.inner(), Ty::Any | Ty::Unknown)
        {
            return None;
        }
        if !self.compatible(&proved, elem) {
            return None;
        }
        self.type_relation().asserted(elem, &proved)?;
        Some(proved)
    }


    /// Why this type cannot be written as JSON, or `None`.
    ///
    /// What the standard defines is what is written, `{}` for a `Map` and a
    /// function left out included, node doing the same. What is left here is
    /// a type nothing has a writer for yet.
    pub(super) fn json_unwritable(&self, t: &Ty, seen: &mut Vec<u32>) -> Option<String> {
        match t.inner() {
            Ty::Num | Ty::NumSet(_) | Ty::Bool | Ty::BoolLit(_) | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)
            | Ty::Null | Ty::Undef | Ty::TypedArray(_) | Ty::RawJson => None,
            // What the standard answers without a document of their own: a
            // `BigInt` throws, a function and a symbol are left out of an
            // object and `null` in an array, and these are objects with no
            // own enumerable properties or array-likes handled specially.
            Ty::BigInt | Ty::Fn(_) | Ty::Symbol | Ty::UniqueSym(_) | Ty::Void
            | Ty::MatchResult | Ty::TemplateStrings | Ty::Arguments => None,
            // A view is written as the value it holds, by that value's own
            // writer, which the view's tables carry an entry for.
            Ty::Iface(_) => None,
            // A described box is written by the walk over the types the
            // program boxes, which is what the sum holding one is handed to:
            // `{}` and `object` are `unknown` with the absences taken out.
            Ty::Described => None,
            Ty::Array(e) => self.json_unwritable(e, seen),
            Ty::Tuple(es) => es.iter().find_map(|e| self.json_unwritable(e, seen)),
            Ty::Shape(i) => {
                // A layout that holds itself is written by a function of its
                // own, so it is as writable as what else it holds.
                if seen.contains(i) {
                    return None;
                }
                let fields = self.a.shapes.get(*i as usize)?.fields.clone();
                seen.push(*i);
                fields.iter().find_map(|f| self.json_unwritable(&f.ty, seen))
            }
            // A class declares its properties once and in one order, and a
            // base's come first because that is the order the constructors
            // assign them in. A `#private` field is not a property.
            Ty::Class(c) => {
                let ci = self.a.classes.get(c)?;
                // A class that holds itself, which is the same question a
                // layout asks and has no index to ask it with.
                let mark = u32::MAX - (self.a.classes.keys().position(|k| k == c).unwrap_or(0) as u32);
                if seen.contains(&mark) {
                    return None;
                }
                seen.push(mark);
                // What `toJSON` answers is what is written, where the class
                // has one, which is the standard's own rule.
                if let Some(sig) = ci.methods.get("toJSON").filter(|s| crate::infer::json_to_json(s)) {
                    let ret = sig.ret.clone();
                    return self.json_unwritable(&ret, seen);
                }
                let fields: Vec<Field> = ci.fields.iter().filter(|f| ci.json_field(&f.name)).cloned().collect();
                fields
                    .iter()
                    .find_map(|f| self.json_unwritable(&f.ty, seen))
            }
            // A record is an object, so what it writes is its entries. Every
            // value has one type, which is the only thing this has to check.
            Ty::Dict(v) => {
                let v = (**v).clone();
                self.json_unwritable(&v, seen)
            }
            // A discriminated union writes whichever member it holds.
            Ty::Union(u) => {
                let members: Vec<Ty> = self.a.unions.get(*u as usize)?.members.iter()
                    .map(|(_, o)| self.a.member_ty(o)).collect();
                members.iter().find_map(|m| self.json_unwritable(m, seen))
            }
            // A tagged value writes whichever shape it holds, so every one of
            // them has to be writable. `unknown`'s six all are, and it is the
            // reason this exists: what a program stringifies is usually what
            // it parsed.
            Ty::Sum(_) | Ty::Unknown => {
                let inner = t.inner().clone();
                let members = self.a.tagged_members(&inner)?;
                // A type made of itself cannot be written out at the call: an
                // `unknown` holds an array of them and a record of them, so
                // the walk would have no end. That one is `ts_json_unknown`,
                // which is the same six shapes as a loop over an explicit
                // stack, so the depth it can write is the depth `JSON.parse`
                // can read. Nothing else is made of itself, and a `Sum` that
                // somehow were would be named here rather than emitted.
                if inner == Ty::Unknown || Some(&inner) == self.a.cell_sum.map(Ty::Sum).as_ref() {
                    return None;
                }
                // A sum made of itself is written by a function of its own,
                // which calls itself where the sum holds another: what is
                // asked here is only whether each shape it holds is writable,
                // and meeting the sum again is meeting what is being asked.
                let mark = match inner {
                    Ty::Sum(i) => u32::MAX / 2 - i,
                    _ => u32::MAX / 2,
                };
                if seen.contains(&mark) {
                    // Except one that also holds the described box: `object`
                    // in a recursive alias leaves the alias's own arrays under
                    // the tags of `unknown`'s cell, which the walk that writes
                    // a box cannot read back.
                    if members.contains(&Ty::Described) {
                        return Some(format!(
                            "`JSON.stringify` of a `{inner}`, which holds itself and `object` beside it, \
                             is not built: narrow it to one of its shapes first"
                        ));
                    }
                    return None;
                }
                seen.push(mark);
                let found = members.iter().find_map(|m| self.json_unwritable(m, seen));
                seen.pop();
                found
            }
            // A `Date` and a `URL` have `toJSON` (ISO string and `href`).
            Ty::Date | Ty::Url => None,
            // Builtins and internal-slot objects with no own enumerable
            // properties write as `{}`.
            other
                if crate::ty::builtin(other).is_some()
                    || matches!(
                        other,
                        Ty::Map(..)
                            | Ty::Set(_)
                            | Ty::Promise(_)
                            | Ty::Regex
                            | Ty::ReadableStream(_)
                            | Ty::StreamReader(_)
                            | Ty::StreamController(_)
                            | Ty::WritableStream(_)
                            | Ty::StreamWriter(_)
                            | Ty::TransformStream(..)
                            | Ty::TransformController(_)
                            | Ty::Iter(_)
                            | Ty::AsyncGen(_)
                            | Ty::Gen(..)
                            | Ty::AsyncLocalStorage(_)
                            | Ty::Worker(..)
                            | Ty::MessagePort(..)
                            | Ty::MessageChannel(..)
                            | Ty::PortEvent(_)
                            | Ty::Never
                    ) =>
            {
                None
            }
            // Builtin namespaces with no value properties (`console`, `Math`,
            // `JSON`, `Reflect`, `Atomics`, `Intl`, ...) write as `{}`.
            Ty::Module(crate::loader::Dep::Builtin(module))
                if *module != "globalThis"
                    && !crate::api::all().any(|m| m.surface == *module && m.is_property) =>
            {
                None
            }
            // Whatever was refused was refused where it was written, and a
            // second sentence here names a type nobody wrote.
            Ty::Error => None,
            other => Some(format!("`JSON.stringify` of a {} is not written yet", self.a.show(other))),
        }
    }

    /// Cycle-safe memoized filter for `Analysis::json_described` in
    /// `finish_analyze`: returns every type in `types` for which
    /// `self.json_unwritable(t, &mut Vec::new()).is_none()`.
    pub(super) fn filter_json_writable(&self, types: Vec<Ty>) -> Vec<Ty> {
        let mut class_ids: HashMap<&str, usize> = HashMap::default();
        class_ids.reserve(self.a.classes.len());
        for (idx, name) in self.a.classes.keys().enumerate() {
            class_ids.insert(name.as_str(), idx);
        }
        struct JsonMemo<'b> {
            class_ids: HashMap<&'b str, usize>,
            /// Cached `(writable, saw_described_sum)` when independent of active cycles.
            shape_ok: Vec<Option<(bool, bool)>>,
            class_ok: Vec<Option<(bool, bool)>>,
            sum_ok: Vec<Option<(bool, bool)>>,
            seen_shapes: HashSet<u32>,
            seen_classes: HashSet<usize>,
            active_sums: HashSet<u32>,
            visited_sums: Vec<u32>,
        }
        impl JsonMemo<'_> {
            /// Returns `(writable, used_cycle, saw_described_sum)`.
            fn check(&mut self, a: &Analysis, t: &Ty) -> (bool, bool, bool) {
                match t.inner() {
                    Ty::Num
                    | Ty::NumSet(_)
                    | Ty::Bool
                    | Ty::BoolLit(_)
                    | Ty::Str
                    | Ty::StrLit(_)
                    | Ty::StrSet(_)
                    | Ty::Null
                    | Ty::Undef
                    | Ty::TypedArray(_)
                    | Ty::RawJson
                    | Ty::BigInt
                    | Ty::Fn(_)
                    | Ty::Symbol
                    | Ty::UniqueSym(_)
                    | Ty::Void
                    | Ty::MatchResult
                    | Ty::TemplateStrings
                    | Ty::Arguments
                    | Ty::Iface(_)
                    | Ty::Described
                    | Ty::Date
                    | Ty::Url
                    | Ty::Error => (true, false, false),
                    Ty::Array(e) | Ty::Dict(e) => self.check(a, e),
                    Ty::Tuple(es) => {
                        let mut any_cyc = false;
                        let mut any_desc = false;
                        for e in es.iter() {
                            let (ok, cyc, desc) = self.check(a, e);
                            any_cyc |= cyc;
                            any_desc |= desc;
                            if !ok {
                                return (false, any_cyc, any_desc);
                            }
                        }
                        (true, any_cyc, any_desc)
                    }
                    Ty::Shape(i) => {
                        let idx = *i as usize;
                        let Some(sh) = a.shapes.get(idx) else {
                            return (true, false, false);
                        };
                        if let Some((ok, desc)) = self.shape_ok[idx] {
                            return (ok, false, desc);
                        }
                        if !self.seen_shapes.insert(*i) {
                            return (true, true, false);
                        }
                        let mut any_cyc = false;
                        let mut any_desc = false;
                        for f in &sh.fields {
                            let (ok, cyc, desc) = self.check(a, &f.ty);
                            any_cyc |= cyc;
                            any_desc |= desc;
                            if !ok {
                                if !any_cyc {
                                    self.shape_ok[idx] = Some((false, any_desc));
                                }
                                return (false, any_cyc, any_desc);
                            }
                        }
                        if !any_cyc {
                            self.shape_ok[idx] = Some((true, any_desc));
                        }
                        (true, any_cyc, any_desc)
                    }
                    Ty::Class(c) => {
                        let Some(ci) = a.classes.get(c) else {
                            return (true, false, false);
                        };
                        let Some(&cid) = self.class_ids.get(c.as_str()) else {
                            return (true, false, false);
                        };
                        if let Some((ok, desc)) = self.class_ok[cid] {
                            return (ok, false, desc);
                        }
                        if !self.seen_classes.insert(cid) {
                            return (true, true, false);
                        }
                        if let Some(sig) =
                            ci.methods.get("toJSON").filter(|s| crate::infer::json_to_json(s))
                        {
                            let (ok, cyc, desc) = self.check(a, &sig.ret);
                            if !cyc {
                                self.class_ok[cid] = Some((ok, desc));
                            }
                            return (ok, cyc, desc);
                        }
                        let mut any_cyc = false;
                        let mut any_desc = false;
                        for f in &ci.fields {
                            if !ci.json_field(&f.name) {
                                continue;
                            }
                            let (ok, cyc, desc) = self.check(a, &f.ty);
                            any_cyc |= cyc;
                            any_desc |= desc;
                            if !ok {
                                if !any_cyc {
                                    self.class_ok[cid] = Some((false, any_desc));
                                }
                                return (false, any_cyc, any_desc);
                            }
                        }
                        if !any_cyc {
                            self.class_ok[cid] = Some((true, any_desc));
                        }
                        (true, any_cyc, any_desc)
                    }
                    Ty::Union(u) => {
                        let Some(info) = a.unions.get(*u as usize) else {
                            return (true, false, false);
                        };
                        let mut any_cyc = false;
                        let mut any_desc = false;
                        for (_, o) in &info.members {
                            let m = a.member_ty(o);
                            let (ok, cyc, desc) = self.check(a, &m);
                            any_cyc |= cyc;
                            any_desc |= desc;
                            if !ok {
                                return (false, any_cyc, any_desc);
                            }
                        }
                        (true, any_cyc, any_desc)
                    }
                    Ty::Sum(_) | Ty::Unknown => {
                        let inner = t.inner();
                        let Some(members) = a.tagged_members(inner) else {
                            return (true, false, false);
                        };
                        if *inner == Ty::Unknown
                            || Some(inner) == a.cell_sum.map(Ty::Sum).as_ref()
                        {
                            return (true, false, false);
                        }
                        let Ty::Sum(id) = *inner else {
                            return (true, false, false);
                        };
                        let idx = id as usize;
                        if let Some((ok, desc)) = self.sum_ok.get(idx).copied().flatten() {
                            return (ok, false, desc);
                        }
                        let has_desc = members.contains(&Ty::Described);
                        if !self.active_sums.insert(id) {
                            return (!has_desc, true, has_desc);
                        }
                        self.visited_sums.push(id);
                        let mut any_cyc = false;
                        let mut any_desc = has_desc;
                        for m in &members {
                            let (ok, cyc, desc) = self.check(a, m);
                            any_cyc |= cyc;
                            any_desc |= desc;
                            if !ok {
                                self.active_sums.remove(&id);
                                if !any_cyc
                                    && let Some(slot) = self.sum_ok.get_mut(idx)
                                {
                                    *slot = Some((false, any_desc));
                                }
                                return (false, any_cyc, any_desc);
                            }
                        }
                        self.active_sums.remove(&id);
                        if !any_cyc
                            && let Some(slot) = self.sum_ok.get_mut(idx)
                        {
                            *slot = Some((true, any_desc));
                        }
                        (true, any_cyc, any_desc)
                    }
                    other
                        if crate::ty::builtin(other).is_some()
                            || matches!(
                                other,
                                Ty::Map(..)
                                    | Ty::Set(_)
                                    | Ty::Promise(_)
                                    | Ty::Regex
                                    | Ty::ReadableStream(_)
                                    | Ty::StreamReader(_)
                                    | Ty::StreamController(_)
                                    | Ty::WritableStream(_)
                                    | Ty::StreamWriter(_)
                                    | Ty::TransformStream(..)
                                    | Ty::TransformController(_)
                                    | Ty::Iter(_)
                                    | Ty::AsyncGen(_)
                                    | Ty::Gen(..)
                                    | Ty::AsyncLocalStorage(_)
                                    | Ty::Worker(..)
                                    | Ty::MessagePort(..)
                                    | Ty::MessageChannel(..)
                                    | Ty::PortEvent(_)
                                    | Ty::Never
                            ) =>
                    {
                        (true, false, false)
                    }
                    Ty::Module(crate::loader::Dep::Builtin(module))
                        if *module != "globalThis"
                            && !crate::api::all()
                                .any(|m| m.surface == *module && m.is_property) =>
                    {
                        (true, false, false)
                    }
                    _ => (false, false, false),
                }
            }
        }
        let mut memo = JsonMemo {
            class_ids,
            shape_ok: vec![None; self.a.shapes.len()],
            class_ok: vec![None; self.a.classes.len()],
            sum_ok: vec![None; self.a.sums.len()],
            seen_shapes: HashSet::default(),
            seen_classes: HashSet::default(),
            active_sums: HashSet::default(),
            visited_sums: Vec::new(),
        };
        types
            .into_iter()
            .filter(|t| {
                memo.seen_shapes.clear();
                memo.seen_classes.clear();
                memo.active_sums.clear();
                memo.visited_sums.clear();
                let (ok, _cyc, saw_desc) = memo.check(&self.a, t);
                if ok && !saw_desc {
                    for &s in &memo.seen_shapes {
                        memo.shape_ok[s as usize] = Some((true, false));
                    }
                    for &c in &memo.seen_classes {
                        memo.class_ok[c] = Some((true, false));
                    }
                    for &s in &memo.visited_sums {
                        if let Some(slot) = memo.sum_ok.get_mut(s as usize) {
                            *slot = Some((true, false));
                        }
                    }
                }
                ok
            })
            .collect()
    }

    /// What an initialiser for this collection looks like, so an array
    /// literal at the call is typed against the entries it is going to become
    /// rather than against nothing.
    fn init_hint(t: &Ty) -> Ty {
        match t {
            Ty::Set(e) => Ty::Array(Arc::clone(e)),
            Ty::Map(k, v) => Ty::Array(Arc::new(Ty::tuple(vec![(**k).clone(), (**v).clone()]))),
            other => other.clone(),
        }
    }

    /// Whether the initialiser holds what the collection was declared to.
    fn check_init(&mut self, want: &Ty, got: &Ty, span: Span) {
        if matches!(got, Ty::Never) || self.compatible(got, want) {
            return;
        }
        // Either of two sources, `members ?? []`: each has to be one, and one
        // that is not says so itself.
        if let (Ty::Sum(_), false) = (got.inner(), got.is_opt())
            && let Some(members) = self.a.tagged_members(got.inner())
        {
            for m in members {
                self.check_init(want, &m, span);
            }
            return;
        }
        // A string iterates by code point, so it is a set's entries the way
        // `ts_str_chars` walks it.
        if let Ty::Set(e) = want
            && got.is_str()
            && self.compatible(&Ty::Str, e)
        {
            return;
        }
        let entries = Self::init_hint(want);
        if self.compatible(got, &entries) {
            return;
        }
        if let Some(source) = self.iterable_elem(got) {
            let element = match &entries { Ty::Array(element) => element.as_ref(), _ => &entries };
            if self.compatible(&source, element) { return; }
        }
        self.err(span, format!("a `{}` is built from a `{entries}`, and this is a `{}`", self.a.show(want), self.a.show(got)));
    }

    /// A literal of callbacks at a call site, checked against the names the
    /// standard gives it.
    ///
    /// The object has to be written out here rather than passed in, which is
    /// what lets the names be read now: a field this does not have is an error
    /// naming it, where a runtime lookup would have been a default nobody
    /// asked for. It is one function because a source, a sink and a
    /// transformer are the same shape with different names in them.
    ///
    /// A callback answers nothing unless its field says `Awaitable`, which a
    /// source's `start` and `pull` do. `void` and `Promise<void>` do not agree
    /// about whether anything comes back, so a callback written one way and
    /// called the other reads a return register nobody wrote; what makes the
    /// two safe together is that the function is written here, so the builder
    /// reads which it is off its type and tells the runtime. That is also why
    /// one that is neither is refused: a type that answers a promise on some
    /// paths and nothing on others has no one way to be called.
    ///
    /// The fields that still answer nothing are the ones whose promise
    /// something would have to wait for and nothing does yet, and an `async`
    /// one of those is refused by name rather than called and not waited for.
    fn callback_literal(
        &mut self,
        e: &'a Expression<'a>,
        what: &str,
        example: &str,
        fields: &[(&str, Ty)],
        unbuilt: &[(&str, &str)],
    ) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                format!("the {what} has to be written out at the call here, as `{example}`"),
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), format!("spreading into a {what} is not supported"));
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), format!("a computed key in a {what} is not supported"));
                continue;
            };
            if let Some((_, why)) = unbuilt.iter().find(|(k, _)| *k == name.as_ref()) {
                self.err(p.value.span(), (*why).to_string());
                continue;
            }
            let Some((_, want)) = fields.iter().find(|(k, _)| *k == name.as_ref()) else {
                self.err(
                    p.value.span(),
                    format!("`{name}` is not a field of a {what}"),
                );
                continue;
            };
            let awaited = matches!(want, Ty::Fn(f) if matches!(f.ret, Ty::Awaitable(_)));
            let is_async = match &p.value {
                Expression::ArrowFunctionExpression(a) => a.r#async,
                Expression::FunctionExpression(f) => f.r#async,
                _ => false,
            };
            if is_async && !awaited {
                self.err(
                    p.value.span(),
                    format!("an `async {name}` is not built yet: nothing waits for the promise a {what}'s `{name}` answers, so it would be called and its outcome lost"),
                );
                continue;
            }
            let got = self.tc_expr(&p.value, Some(want));
            self.check(p.value.span(), &got, want);
        }
    }

    /// A function of no arguments answering nothing, which is what `cancel`,
    /// `close` and `abort` all are here.
    fn takes_nothing(&self) -> Ty {
        Ty::Fn(Arc::new(crate::ty::FnTy::new(Vec::new(), Ty::Void)))
    }

    fn takes(&self, params: Vec<Ty>) -> Ty {
        Ty::Fn(Arc::new(crate::ty::FnTy::new(params, Ty::Void)))
    }

    /// The same for a callback the stream waits on, which may answer nothing
    /// or a promise of nothing.
    fn takes_awaited(&self, params: Vec<Ty>) -> Ty {
        Ty::Fn(Arc::new(crate::ty::FnTy::new(params, Ty::Awaitable(Arc::new(Ty::Void)))))
    }

    /// What a stream carries, off the type argument where one is written.
    ///
    /// Bytes by default, because that is what a body is. A chunk has to be a
    /// non-nullable counted pointer (`ptr` ABI with a `TsElemOps` pair), since
    /// `runtime/stream.c` queues chunks as `void *`, retains/releases them
    /// through `chunk_ops`, and hands `chunk_ops` to the promise a read
    /// answers. Strings, typed arrays, classes, object shapes, builtins
    /// (`VideoFrame`, `AudioData`, ...), and non-optional unions/sums of
    /// counted values all satisfy this; unboxed primitives like `number` or
    /// `boolean` are refused by name rather than answered wrongly.
    fn chunk_arg(&mut self, n: &'a NewExpression<'a>, at: usize, what: &str) -> Ty {
        let Some(a) = &n.type_arguments else {
            return Ty::TypedArray(crate::ty::Prim::U8);
        };
        let Some(p) = a.params.get(at) else {
            return Ty::TypedArray(crate::ty::Prim::U8);
        };
        let t = self.resolve(p);
        let ok = !t.is_opt()
            && !matches!(t.inner(), Ty::Awaitable(_) | Ty::Addon(_))
            && crate::own::table::runtime_counts(&t)
            && t.ll_held(crate::ty::Repr::F64) == "ptr";
        if ok {
            t
        } else {
            self.err(
                n.span,
                format!("a `{what}` carries counted object/string/typed-array chunks here; this one says {}", self.a.show(&t)),
            );
            Ty::TypedArray(crate::ty::Prim::U8)
        }
    }

    /// The underlying source of `new ReadableStream`, checked at the call.
    ///
    /// Three functions, each with the signature the standard gives it, and
    /// nothing else: `type: "bytes"` is the BYOB reader, which waits on the
    /// aliasing decision, and it says so by name rather than being taken and
    /// ignored.
    ///
    /// `start` and `pull` may answer a promise, and the stream waits on it:
    /// nothing is pulled until `start`'s has fulfilled, a second `pull` is not
    /// made until the first one's has, and either rejecting fails the stream
    /// with the reason. `cancel` still answers nothing, because its promise
    /// would have to settle `cancel()` and reach a `for await` that breaks,
    /// and neither waits for one.
    fn stream_source(&mut self, e: &'a Expression<'a>, ctl: &Ty) {
        let takes_ctl = self.takes_awaited(vec![ctl.clone()]);
        let awaited = self.takes_awaited(Vec::new());
        self.callback_literal(
            e,
            "`ReadableStream` source",
            "{ pull(c) { ... } }",
            &[
                ("start", takes_ctl.clone()),
                ("pull", takes_ctl),
                ("cancel", awaited),
            ],
            &[(
                "type",
                "`type: \"bytes\"` is the BYOB reader, which is not built yet",
            )],
        );
    }

    /// The underlying sink of `new WritableStream`. `write` is handed the chunk
    /// and the controller, which is the writable under a second type.
    ///
    /// `start`, `write` and `close` may answer a promise, and the stream waits
    /// on it: nothing is written before `start`'s has fulfilled, one write is
    /// in flight at a time and settles with its promise, and `close()` settles
    /// with the sink's. `abort` still answers nothing.
    fn stream_sink(&mut self, e: &'a Expression<'a>, chunk: &Ty, ctl: &Ty) {
        let takes_ctl = self.takes_awaited(vec![ctl.clone()]);
        let takes_chunk = self.takes_awaited(vec![chunk.clone(), ctl.clone()]);
        let awaited = self.takes_awaited(Vec::new());
        let none = self.takes_nothing();
        self.callback_literal(
            e,
            "`WritableStream` sink",
            "{ write(chunk) { ... } }",
            &[
                ("start", takes_ctl),
                ("write", takes_chunk),
                ("close", awaited),
                ("abort", none),
            ],
            &[(
                "type",
                "a `WritableStream` has no `type`; the standard reserves the field and defines no value for it",
            )],
        );
    }

    /// The transformer of `new TransformStream`. `transform` is handed a chunk
    /// and the controller it enqueues the result through.
    fn stream_transformer(&mut self, e: &'a Expression<'a>, chunk: &Ty, ctl: &Ty) {
        let takes_ctl = self.takes(vec![ctl.clone()]);
        let takes_chunk = self.takes(vec![chunk.clone(), ctl.clone()]);
        self.callback_literal(
            e,
            "transformer",
            "{ transform(chunk, c) { ... } }",
            &[
                ("start", takes_ctl.clone()),
                ("transform", takes_chunk),
                ("flush", takes_ctl),
            ],
            &[
                (
                    "readableType",
                    "`readableType` is reserved by the standard and defines no value",
                ),
                (
                    "writableType",
                    "`writableType` is reserved by the standard and defines no value",
                ),
                (
                    "cancel",
                    "a transformer's `cancel` is not built yet; the readable half's own is what a consumer reaches",
                ),
            ],
        );
    }

    /// `{ highWaterMark }`, which is the half of a queuing strategy that means
    /// anything here. A `size` function would let a program count a chunk as
    /// something other than one, and nothing reads that yet, so it is refused
    /// by name rather than accepted and ignored.
    fn queuing_strategy(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e else {
            let got = self.tc_expr(e, None);
            match got.peel_opt() {
                Ty::Undef | Ty::Void | Ty::Unknown | Ty::Any | Ty::Error => {}
                Ty::Shape(i) | Ty::Iface(i) => {
                    if let Some(ty) = self.a.shapes.get(*i as usize).and_then(|s| {
                        s.field("highWaterMark")
                            .map(|(_, f)| f.ty.clone())
                            .or_else(|| s.accessed("highWaterMark"))
                    }) {
                        self.check(e.span(), &ty, &Ty::Num.opt());
                    }
                }
                Ty::Class(c) => {
                    if let Some(ty) = self.a.classes.get(c).and_then(|ci| {
                        ci.fields
                            .iter()
                            .find(|f| f.name == "highWaterMark")
                            .map(|f| f.ty.clone())
                            .or_else(|| ci.getters.get("highWaterMark").map(|g| g.ret.clone()))
                    }) {
                        self.check(e.span(), &ty, &Ty::Num.opt());
                    }
                }
                _ => {
                    self.err(
                        e.span(),
                        "the strategy has to be written out at the call here, as `{ highWaterMark: 4 }`",
                    );
                }
            }
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "spreading into a strategy is not supported");
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), "a computed key in a strategy is not supported");
                continue;
            };
            match name.as_ref() {
                "highWaterMark" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Num));
                    self.check(p.value.span(), &got, &Ty::Num);
                }
                "size" => self.err(
                    p.value.span(),
                    "a `size` of a strategy is not built yet: a chunk counts as one, which is the default strategy the standard gives",
                ),
                other => self.err(
                    p.value.span(),
                    format!("`{other}` is not a field of a queuing strategy"),
                ),
            }
        }
    }

    /// `new Response(body, init)`, the init checked where it is given.
    ///
    /// Written out at the call its names are read now: an option this does
    /// not have is an error naming it, and nothing is laid out for it. Any
    /// other init is a value of a layout, a `ResponseInit` held in a variable
    /// or built up beside the call, and the lowering reads the members the
    /// standard names off it as the program runs.
    fn response_init(&mut self, e: &'a Expression<'a>) {
        let Some(o) = Self::written_out(e) else {
            let hint = self.platform_type("ResponseInit", e.span());
            let got = self.tc_expr(e, hint.as_ref());
            self.init_value(e.span(), &got, "new Response", "{ status: 404 }");
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let Some(name) = p.key.static_name() else { continue };
            match name.as_ref() {
                "status" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Num));
                    self.check(p.value.span(), &got, &Ty::Num);
                }
                "statusText" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Str));
                    self.check(p.value.span(), &got, &Ty::Str);
                }
                "headers" => self.response_init_headers(&p.value),
                other => self.err(
                    p.value.span(),
                    format!("`{other}` is not an option of a `Response` init"),
                ),
            }
        }
    }

    /// An init written out at the call with every name written too, which is
    /// the one read while compiling. A spread or a computed name makes it a
    /// value like any other, whose members are known as the program runs.
    pub(super) fn written_out(e: &'a Expression<'a>) -> Option<&'a ObjectExpression<'a>> {
        let Expression::ObjectExpression(o) = e.without_parentheses() else { return None };
        o.properties
            .iter()
            .all(|p| matches!(p, ObjectPropertyKind::ObjectProperty(p) if p.key.static_name().is_some()))
            .then_some(&**o)
    }

    /// Whether argument `i` of a member is its options written as a value:
    /// an object with a spread or a computed name in the position of a
    /// member that reads its options off whatever it is handed. Such an
    /// object is laid out as what it holds, where the `unknown` the table
    /// declares there would make a record of it that names no member.
    pub(super) fn options_as_value(member: &crate::api::Member, i: usize, e: &'a Expression<'a>) -> bool {
        member.bag.is_some()
            && i + 1 == (member.params)(&Ty::Void).len()
            && matches!(e.without_parentheses(), Expression::ObjectExpression(_))
            && Self::written_out(e).is_none()
    }

    /// An init that is a value: a layout, or nothing where the position is
    /// optional. What each member may be is the lowering's to read, since it
    /// is what reads them.
    pub(super) fn init_value(&mut self, span: Span, got: &Ty, what: &str, example: &str) {
        let no_null = got.nullish().is_none_or(|n| !n.null);
        if no_null && matches!(got.inner(), Ty::Shape(_) | Ty::Iface(_) | Ty::Undef | Ty::Void | Ty::Error) {
            return;
        }
        // The object of the kind being made, whose own members are the
        // init's: `new Response(body, res)` and `new Request(url, req)`.
        let same_kind = match what {
            "new Response" => Ty::Response,
            "new Request" => Ty::Request,
            _ => Ty::Error,
        };
        if no_null && *got.inner() == same_kind {
            return;
        }
        self.err(
            span,
            format!(
                "`{what}` takes its init as an object, written out as `{example}` or held in a value of that shape, and this is a {}",
                self.a.show(got)
            ),
        );
    }

    fn response_init_headers(&mut self, e: &'a Expression<'a>) {
        let Some(o) = Self::written_out(e) else {
            self.headers_init_value(e, "the headers of a `Response` init");
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
            let got = self.tc_expr(&p.value, Some(&Ty::Str));
            self.check(p.value.span(), &got, &Ty::Str);
        }
    }

    /// A header set that is a value: a `Headers`, a record, an array of
    /// pairs, or a layout of strings. An object written with a spread or a
    /// computed name is a record, which is what holds names known late.
    pub(super) fn headers_init_value(&mut self, e: &'a Expression<'a>, what: &str) {
        let hint = match e.without_parentheses() {
            Expression::ObjectExpression(_) => Some(Ty::Dict(Arc::new(Ty::Str))),
            Expression::ArrayExpression(_) => {
                let pair = Ty::Tuple(crate::ty::TupleTy::required(vec![Ty::Str, Ty::Str]));
                Some(Ty::Array(Arc::new(pair)))
            }
            _ => self.platform_type("HeadersInit", e.span()),
        };
        let got = self.tc_expr(e, hint.as_ref());
        if !self.a.fills_headers(&got) && got != Ty::Error {
            self.err(
                e.span(),
                format!(
                    "{what} are a `Headers`, a record of strings, an array of `[name, value]` pairs or an object of strings, and this is a {}",
                    self.a.show(&got)
                ),
            );
        }
    }

    /// An options object written out at the call, whose fields are all
    /// booleans from a known set.
    ///
    /// The compiler reads these at the call site rather than laying an object
    /// out, so what it accepts has to be exactly what it can read: a literal,
    /// with `true` or `false` against a name the standard has. A misspelled
    /// option that was quietly ignored is how a `fatal` decoder stops being
    /// fatal without anything saying so.
    /// The same as `check_flag_options` for options whose value is a number.
    ///
    /// The value is an ordinary expression rather than a literal: a maximum
    /// length computed from something is as ordinary as one written down, and
    /// what has to be at the call site is the object, so that the set of
    /// fields is known.
    /// The same again, for options whose value is a type other than a number.
    /// An options bag whose keys each have a type of their own.
    ///
    /// A key nobody meant is a compile error naming it, which is what every
    /// options bag here does: the alternative is a setting that silently did
    /// not happen.
    fn check_options(&mut self, e: &'a Expression<'a>, allowed: &[(&str, Ty)], what: &str) {
        let names = || allowed.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(" and ");
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                format!(
                    "`{what}` options have to be written out here, as `{{ {} }}`",
                    allowed[0].0
                ),
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), format!("`{what}` options take no spread"));
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), format!("`{what}` options take a plain name"));
                continue;
            };
            let Some((_, want)) = allowed.iter().find(|(k, _)| *k == name.as_ref()) else {
                self.err(
                    e.span(),
                    format!("`{what}` has no `{name}` option; it takes {}", names()),
                );
                continue;
            };
            let got = self.tc_expr(&p.value, Some(want));
            self.check_assign(p.value.span(), &got, want);
        }
    }

    fn check_num_options(&mut self, e: &'a Expression<'a>, allowed: &[&str], what: &str) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                format!("`{what}` options have to be written out here, as `{{ {}: 16 }}`", allowed[0]),
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), format!("`{what}` options take no spread"));
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), format!("`{what}` options take a plain name"));
                continue;
            };
            if !allowed.contains(&name.as_ref()) {
                self.err(
                    e.span(),
                    format!("`{what}` has no `{name}` option; it takes {}", allowed.join(" and ")),
                );
                continue;
            }
            let got = self.tc_expr(&p.value, Some(&Ty::Num));
            self.check_assign(p.value.span(), &got, &Ty::Num);
        }
    }

    /// `new CustomEvent`'s options, whose `detail` is whatever the program put
    /// in it and whose other two are flags. One checker rather than two calls,
    /// because the values have different types and every other options object
    /// here has one.
    fn custom_event_options(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                "`new CustomEvent` options have to be written out here, as `{ detail: x }`",
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "`new CustomEvent` options take no spread");
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), "`new CustomEvent` options take a plain name");
                continue;
            };
            match name.as_ref() {
                "detail" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Unknown));
                    self.check_assign(p.value.span(), &got, &Ty::Unknown);
                }
                // Written out as `true` or `false`, which is what every
                // options flag here asks: the lowering reads the answer at
                // compile time and hands the runtime a bit.
                "bubbles" | "cancelable" | "composed" => {
                    if !matches!(p.value, Expression::BooleanLiteral(_)) {
                        self.err(
                            e.span(),
                            format!("`{name}` has to be written as `true` or `false` here"),
                        );
                    }
                }
                other => self.err(
                    e.span(),
                    format!(
                        "`new CustomEvent` has no `{other}` option; it takes detail, \
                         bubbles, cancelable and composed"
                    ),
                ),
            }
        }
    }

    /// `new ErrorEvent`'s, which are written out at the call as every event
    /// constructor's are: the lowering reads each off the literal.
    fn error_event_options(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            self.err(e.span(), "`new ErrorEvent` options have to be written out here, as `{ message: m }`");
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "`new ErrorEvent` options take no spread");
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), "`new ErrorEvent` options take a plain name");
                continue;
            };
            match name.as_ref() {
                "message" | "filename" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Str));
                    self.check_assign(p.value.span(), &got, &Ty::Str);
                }
                "lineno" | "colno" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Num));
                    self.check_assign(p.value.span(), &got, &Ty::Num);
                }
                "error" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Unknown));
                    self.check_assign(p.value.span(), &got, &Ty::Unknown);
                }
                "bubbles" | "cancelable" | "composed" => {
                    if !matches!(p.value, Expression::BooleanLiteral(_)) {
                        self.err(e.span(), format!("`{name}` has to be written as `true` or `false` here"));
                    }
                }
                other => self.err(
                    e.span(),
                    format!(
                        "`new ErrorEvent` has no `{other}` option; it takes message, filename, \
                         lineno, colno, error, bubbles, cancelable and composed"
                    ),
                ),
            }
        }
    }

    /// The same, for options whose values are strings.
    fn check_str_options(&mut self, e: &'a Expression<'a>, allowed: &[&str], what: &str) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                format!(
                    "`{what}` options have to be written out here, as `{{ {}: \"x\" }}`",
                    allowed[0]
                ),
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), format!("`{what}` options take no spread"));
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), format!("`{what}` options take a plain name"));
                continue;
            };
            if !allowed.contains(&name.as_ref()) {
                self.err(
                    e.span(),
                    format!("`{what}` has no `{name}` option; it takes {}", allowed.join(" and ")),
                );
                continue;
            }
            let got = self.tc_expr(&p.value, Some(&Ty::Str));
            self.check_assign(p.value.span(), &got, &Ty::Str);
        }
    }

    /// `new CloseEvent`'s options (`wasClean`, `code`, `reason`, `bubbles`,
    /// `cancelable`, `composed`).
    fn close_event_options(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            self.err(
                e.span(),
                "`new CloseEvent` options have to be written out here, as `{ code: 1000 }`",
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "`new CloseEvent` options take no spread");
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), "`new CloseEvent` options take a plain name");
                continue;
            };
            match name.as_ref() {
                "wasClean" | "bubbles" | "cancelable" | "composed" => {
                    let want = Ty::Bool.opt();
                    let got = self.tc_expr(&p.value, Some(&want));
                    self.check_assign(p.value.span(), &got, &want);
                }
                "code" => {
                    let want = Ty::Num.opt();
                    let got = self.tc_expr(&p.value, Some(&want));
                    self.check_assign(p.value.span(), &got, &want);
                }
                "reason" => {
                    let want = Ty::Str.opt();
                    let got = self.tc_expr(&p.value, Some(&want));
                    self.check_assign(p.value.span(), &got, &want);
                }
                other => self.err(
                    e.span(),
                    format!(
                        "`new CloseEvent` has no `{other}` option; it takes wasClean, code, \
                         reason, bubbles, cancelable and composed"
                    ),
                ),
            }
        }
    }

    /// `new MessageEvent`'s options (`data`, `origin`, `lastEventId`, `source`,
    /// `ports`, `bubbles`, `cancelable`, `composed`).
    fn message_event_options(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            self.err(
                e.span(),
                "`new MessageEvent` options have to be written out here, as `{ data: x }`",
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "`new MessageEvent` options take no spread");
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), "`new MessageEvent` options take a plain name");
                continue;
            };
            match name.as_ref() {
                "data" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Unknown));
                    self.check_assign(p.value.span(), &got, &Ty::Unknown);
                }
                "origin" | "lastEventId" => {
                    let want = Ty::Str.opt();
                    let got = self.tc_expr(&p.value, Some(&want));
                    self.check_assign(p.value.span(), &got, &want);
                }
                "source" => {
                    let want = Ty::EventTarget.opt_with(crate::ty::Nullish::BOTH);
                    let got = self.tc_expr(&p.value, Some(&want));
                    self.check_assign(p.value.span(), &got, &want);
                }
                "ports" => {
                    let want = Ty::Array(Arc::new(Ty::EventTarget)).opt();
                    let got = self.tc_expr(&p.value, Some(&want));
                    self.check_assign(p.value.span(), &got, &want);
                }
                "bubbles" | "cancelable" | "composed" => {
                    let want = Ty::Bool.opt();
                    let got = self.tc_expr(&p.value, Some(&want));
                    self.check_assign(p.value.span(), &got, &want);
                }
                other => self.err(
                    e.span(),
                    format!(
                        "`new MessageEvent` has no `{other}` option; it takes data, origin, \
                         lastEventId, source, ports, bubbles, cancelable and composed"
                    ),
                ),
            }
        }
    }

    /// `new EventTarget()`, `new Event(type, options)` and `new CustomEvent(
    /// type, options)`, and the `super(...)` of a program's class over the
    /// first two, which takes what `new` does.
    pub(super) fn tc_event_constructor(
        &mut self,
        cname: &str,
        arguments: &'a [Argument<'a>],
        span: Span,
    ) -> Ty {
        if cname == "EventTarget" {
            if !arguments.is_empty() {
                self.err(span, "`new EventTarget` takes nothing");
            }
            return Ty::EventTarget;
        }
        match arguments.first().and_then(|a| a.as_expression()) {
            Some(e) => {
                let got = self.tc_expr(e, Some(&Ty::Str));
                self.check_assign(e.span(), &got, &Ty::Str);
            }
            None => self.err(span, format!("`new {cname}` needs the name it fires under")),
        }
        if let Some(e) = arguments.get(1).and_then(|a| a.as_expression()) {
            if cname == "CustomEvent" {
                self.custom_event_options(e);
            } else if cname == "ErrorEvent" {
                self.error_event_options(e);
            } else if cname == "CloseEvent" {
                self.close_event_options(e);
            } else if cname == "MessageEvent" {
                self.message_event_options(e);
            } else {
                self.check_bool_options(e, &["bubbles", "cancelable", "composed"], "new Event");
            }
        }
        if arguments.len() > 2 {
            self.err(span, format!("`new {cname}` takes a name and its options"));
        }
        match cname {
            "Event" => Ty::Event,
            "ErrorEvent" => Ty::ErrorEvent,
            "CloseEvent" => Ty::CloseEvent,
            "MessageEvent" => Ty::MessageEvent,
            _ => Ty::CustomEvent,
        }
    }

    /// Options an object literal writes out, each a boolean the call is
    /// handed as it stands rather than one it has to know while compiling.
    fn check_bool_options(&mut self, e: &'a Expression<'a>, allowed: &[&str], what: &str) {
        let Expression::ObjectExpression(o) = e.without_parentheses() else {
            self.err(
                e.span(),
                format!("`{what}` options have to be an object written out here, as `{{ cancelable: true }}`"),
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), format!("`{what}` options take no spread"));
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), format!("`{what}` options take a plain name"));
                continue;
            };
            if !allowed.contains(&name.as_ref()) {
                self.err(
                    e.span(),
                    format!("`{what}` has no `{name}` option; it takes {}", allowed.join(" and ")),
                );
                continue;
            }
            let want = Ty::Bool.opt();
            let got = self.tc_expr(&p.value, Some(&want));
            self.check_assign(p.value.span(), &got, &want);
        }
    }

    fn check_flag_options(&mut self, e: &'a Expression<'a>, allowed: &[&str], what: &str) {
        let Expression::ObjectExpression(o) = e else {
            self.err(
                e.span(),
                format!("`{what}` options have to be written out here, as `{{ fatal: true }}`"),
            );
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), format!("`{what}` options take no spread"));
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), format!("`{what}` options take a plain name"));
                continue;
            };
            if !allowed.contains(&name.as_ref()) {
                self.err(
                    e.span(),
                    format!("`{what}` has no `{name}` option; it takes {}", allowed.join(" and ")),
                );
                continue;
            }
            if !matches!(p.value, Expression::BooleanLiteral(_)) {
                self.err(e.span(), format!("`{name}` has to be written as `true` or `false` here"));
            }
        }
    }

    /// Boolean flag options accepting either a call-site object literal with
    /// arbitrary boolean/undefined expressions or a held options object (or
    /// `undefined`/`null`) whose matching flag fields are booleans.
    fn check_dynamic_flag_options(&mut self, e: &'a Expression<'a>, allowed: &[&str], what: &str) {
        if let Some(o) = Self::written_out(e) {
            let want = Ty::Bool.opt();
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else { continue };
                let Some(name) = p.key.static_name() else { continue };
                if !allowed.contains(&name.as_ref()) {
                    self.err(
                        p.value.span(),
                        format!("`{what}` has no `{name}` option; it takes {}", allowed.join(" and ")),
                    );
                    continue;
                }
                let got = self.tc_expr(&p.value, Some(&want));
                self.check_assign(p.value.span(), &got, &want);
            }
            return;
        }
        let got = self.tc_expr(e, None);
        if got.refused() {
            return;
        }
        match got.peel_opt() {
            Ty::Undef | Ty::Null | Ty::Void => {}
            Ty::Shape(i) | Ty::Iface(i) => {
                let want = Ty::Bool.opt();
                for &name in allowed {
                    if let Some(ty) = self.a.shapes.get(*i as usize).and_then(|s| {
                        s.field(name)
                            .map(|(_, f)| f.ty.clone())
                            .or_else(|| s.accessed(name))
                    }) && !matches!(ty, Ty::Undef | Ty::Void)
                        && !self.compatible(&ty, &want)
                    {
                        self.err(
                            e.span(),
                            format!(
                                "`{what}` option `{name}` must be a boolean; this is a {}",
                                self.a.show(&ty)
                            ),
                        );
                    }
                }
            }
            _ => {
                self.err(
                    e.span(),
                    format!("`{what}` options must be an object; this is a {}", self.a.show(&got)),
                );
            }
        }
    }

    /// `emitter.on("name", listener)`, whose second argument is typed from the
    /// first.
    ///
    /// The name has to be written out. A computed one has no listener
    /// signature this could check, and guessing one would accept a callback
    /// the runtime is about to call through a pointer of a different type,
    /// which is undefined whatever the ABI happens to do.
    fn tc_listener(
        &mut self,
        surface: &'static str,
        recv: &Ty,
        c: &'a CallExpression<'a>,
        what: &str,
        span: Span,
    ) -> Ty {
        // Which spelling, which decides the row: `on("message", ...)` takes
        // the arguments and `addEventListener("message", ...)` takes one
        // event object, and the same name names both.
        let dom = crate::api::event::is_dom_method(what);
        let known = crate::api::event::names_on(surface, dom).join("`, `");
        // The standard's third argument, whose `once` is the one option an
        // object with no tree under it can honour: `capture` and `passive`
        // describe the tree, and `signal` is refused where `EventTarget`
        // refuses it.
        let options = what == "addEventListener" && c.arguments.len() == 3;
        if c.arguments.len() != 2 && !options {
            self.err(span, format!("`{what}` takes an event name and a listener"));
            return recv.clone();
        }
        if options {
            match c.arguments[2].as_expression() {
                Some(e) => self.check_flag_options(e, &["once"], what),
                None => self.err(span, "the options cannot be spread".to_string()),
            }
        }
        let Some(name_expr) = c.arguments[0].as_expression() else {
            self.err(span, "an event name cannot be spread".to_string());
            return recv.clone();
        };
        // The literal as written, and then as a type: `on("data", ...)` is the
        // ordinary spelling, and a `const` holding one is still decidable
        // because its type is the literal. Typing the argument with no hint
        // widens it to `string`, which is why the source is read first.
        let name = match name_expr {
            Expression::StringLiteral(l) => Some(l.value.to_string()),
            _ => match self.tc_expr(name_expr, None).inner() {
                Ty::StrLit(l) => Some(l.clone()),
                _ => None,
            },
        };
        let Some(name) = name else {
            self.err(
                name_expr.span(),
                format!(
                    "an event name has to be written out here, because it is \
                     what decides the listener's parameters. One of `{known}`"
                ),
            );
            return recv.clone();
        };
        let Some(ev) = crate::api::event::find(surface, &name, dom) else {
            self.err(
                name_expr.span(),
                format!("`{}` has no `{name}` event. One of `{known}`", self.a.show(recv)),
            );
            return recv.clone();
        };
        // An event node has and this compiler does not store. The row exists
        // so that this reads as a gap here rather than as a claim that node's
        // surface has no such event.
        if ev.set.is_empty() {
            self.err(
                name_expr.span(),
                format!(
                    "`{}`'s `{name}` event is declared and not built yet",
                    self.a.show(recv)
                ),
            );
            return recv.clone();
        }
        // The same context a member's `from` rule gets, because one of these
        // parameters is a record and a record is interned rather than named.
        let want = {
            let mut cx =
                RetCtx {
                    inf: self,
                    member: "",
                    args: Vec::new(),
                    type_args: Vec::new(),
                    names: Vec::new(),
                    opts: Vec::new(),
                    literals: Vec::new(),
                    // The emitter, which `data` reads: what a stream hands a
                    // listener is what that stream carries.
                    recv: recv.clone(),
                    proves: Vec::new(),
                    at: None,
                    intl: None,
                    query_reads: None,
                };
            crate::api::event::listener_ty(&mut cx, ev)
        };
        if let Some(e) = c.arguments[1].as_expression() {
            let got = self.tc_expr(e, Some(&want));
            self.check_assign(e.span(), &got, &want);
        }
        // Node answers the emitter so that registrations chain.
        recv.clone()
    }

    /// What `new Worker` is handed beside its file.
    ///
    /// `workerData` is the value the worker starts with, and it is copied to
    /// it as a message is, so it may be whatever a message may be. `name` is
    /// what the thread calls itself, which `threadName` answers at both ends
    /// and which `top` and `perf` also show.
    fn tc_worker_options(&mut self, e: &'a Expression<'a>) {
        let Expression::ObjectExpression(o) = e else {
            self.err(e.span(), "`new Worker` options have to be written out here, as `{ workerData }`");
            return;
        };
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(e.span(), "`new Worker` options take no spread");
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(e.span(), "`new Worker` options take a plain name");
                continue;
            };
            match name.as_ref() {
                "workerData" => {
                    let got = self.tc_expr(&p.value, None);
                    let sent = if matches!(got.inner(), Ty::Any) { Ty::Unknown } else { got };
                    if let Err(why) = self.sendable(&sent) {
                        self.err(p.value.span(), format!("this cannot cross to a worker: {why}"));
                    }
                }
                "name" => {
                    let got = self.tc_expr(&p.value, Some(&Ty::Str));
                    self.check_assign(p.value.span(), &got, &Ty::Str);
                }
                _ => self.err(
                    e.span(),
                    format!("`new Worker` has no `{name}` option; it takes workerData and name"),
                ),
            }
        }
    }

    /// Whether a value of this type may be handed to another thread, as a
    /// message or as `workerData`: its copy can be written, and it has the id
    /// the far end reads it by.
    pub(super) fn sendable(&self, t: &Ty) -> Result<(), String> {
        self.cloned.borrow_mut().push(t.clone());
        crate::infer::crossable(&self.a, t)?;
        // Read as an `unknown` at the other end, which is what files its type
        // among those a box names and so gives it the id the message carries.
        // A union with no layout in common is widened into one where it is
        // sent, member by member, so each of them is what is filed.
        let read = match self.a.tagged_members(t.inner()) {
            Some(members) if matches!(t.inner(), Ty::Sum(_)) => members.iter().all(|m| self.compatible(m, &Ty::Unknown)),
            _ => self.compatible(t, &Ty::Unknown),
        };
        if read {
            Ok(())
        } else {
            Err(format!("a `{}` has no id a message can carry", self.a.show(t)))
        }
    }

    /// What `new WASI` accepts, which is node's option list and no more.
    fn tc_wasi_options(&mut self, n: &'a NewExpression<'a>) {
        let Some(opts) = n.arguments.first().and_then(|a| a.as_expression()) else {
            return;
        };
        let Expression::ObjectExpression(o) = opts else {
            self.err(n.span, "the options for `new WASI` have to be written out at the call");
            return;
        };
        let strings = Ty::Array(Arc::new(Ty::Str));
        let record = Ty::Dict(Arc::new(Ty::Str));
        for p in &o.properties {
            let ObjectPropertyKind::ObjectProperty(p) = p else {
                self.err(o.span, "a spread cannot name a `WASI` option");
                continue;
            };
            let Some(name) = p.key.static_name() else {
                self.err(o.span, "a computed key cannot name a `WASI` option");
                continue;
            };
            let want = match name.as_ref() {
                "args" => strings.clone(),
                "env" | "preopens" => record.clone(),
                "version" => Ty::Str,
                "returnOnExit" => Ty::Bool,
                // Redirecting a descriptor is node's, and this host hands the
                // module the process's own three. Saying so beats accepting a
                // number nothing reads.
                "stdin" | "stdout" | "stderr" => {
                    self.err(p.span, format!("`{name}` is not a `WASI` option this compiler builds; the module is given this process's own descriptors"));
                    continue;
                }
                _ => {
                    self.err(p.span, format!("`{name}` is not a `WASI` option"));
                    continue;
                }
            };
            let got = self.tc_expr(&p.value, Some(&want));
            self.check_assign(p.value.span(), &got, &want);
            if name == "version"
                && let Expression::StringLiteral(s) = &p.value
                && s.value != "preview1"
            {
                self.err(p.span, format!("`{}` is not a WASI version this compiler builds", s.value));
            }
            if name == "returnOnExit" {
                let on = matches!(&p.value, Expression::BooleanLiteral(b) if b.value);
                if on {
                    self.err(p.span, "`returnOnExit: true` is not built: `proc_exit` ends this process rather than returning through `start`");
                }
            }
        }
    }

    pub(super) fn tc_new(&mut self, n: &'a NewExpression<'a>, hint: Option<&Ty>) -> Ty {
        // An empty ES5 constructor with `F.prototype = Object.create(null)`
        // constructs a null-prototype dictionary (`Object.create(null)`).
        if let Expression::Identifier(id) = n.callee.without_parentheses()
            && let Some(sym) = self.sym_of(id)
            && self.a.null_proto_ctors.contains(&sym)
        {
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    self.tc_expr(e, None);
                }
            }
            return Ty::Dict(Arc::new(Ty::Any));
        }
        // A function whose prototype the program set: an object of its
        // class, with the function run over it.
        if let Expression::Identifier(id) = n.callee.without_parentheses()
            && let Some((class, runs)) = self.sym_of(id).and_then(|s| self.a.proto_ctors.get(&s)).cloned()
        {
            let callee = self.tc_expr(&n.callee, None);
            match callee.inner() {
                Ty::Fn(sig) if runs => {
                    let sig = (**sig).clone();
                    self.tc_arguments(&n.arguments, n.span,
                        ArgumentTypes { params: &sig.params, min_args: sig.min_args, rest: sig.rest },
                        "this constructor");
                }
                _ => {
                    for arg in &n.arguments {
                        if let Some(e) = arg.as_expression() {
                            self.tc_expr(e, None);
                        }
                    }
                }
            }
            self.constructed(&class);
            let made = Ty::Class(class);
            if let Some(want) = hint
                && !matches!(want.inner(), Ty::Unknown | Ty::Any | Ty::Void | Ty::Never)
                && !self.compatible(&made, want)
                && {
                    let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                    let tsc_ok = self.checked_type(n.node_id()).is_some_and(|ct| {
                        self.checked_is_any(ct)
                            || self.enclosing_return_accepts(n.node_id(), ct)
                            || (self.enclosing_return_fn(n.node_id()).is_none()
                                && self.checked_type(n.callee.node_id()).is_some_and(|ft| {
                                    matches!(
                                        self.checked().checker.view(ft),
                                        checker::TypeView::Object(obj) if !obj.constructs.is_empty()
                                    )
                                }))
                    });
                    is_js || tsc_ok
                }
                && let Some(plan) = self.type_relation().asserted(&made, want)
                && self.asserted_covers_all(&made, &plan)
            {
                self.a.implied_narrow.insert((self.scope, n.node_id()), want.clone());
                return want.clone();
            }
            return made;
        }
        // Named classes keep their direct allocation path. A constructor
        // held in a variable, property, or returned by a call is a value.
        let held = self.class_value(&n.callee)
            .is_some_and(|class| self.a.class_closures.contains_key(&class))
            || match n.callee.without_parentheses() {
            Expression::Identifier(id) => self.sym_of(id)
                .and_then(|s| self.var_ty_of(s)).is_some(),
            Expression::StaticMemberExpression(m) => match self.module_of(&m.object) {
                Some(Dep::File(file)) => self.exports[file as usize]
                    .get(m.property.name.as_str()).is_some_and(|e| e.var.is_some()),
                None => !matches!(&m.object, Expression::Identifier(id) if self.sym_of(id).is_none())
                    && self.namespace_of(&m.object).is_none(),
                _ => false,
            },
            _ => true,
        };
        if held {
            let callee = self.tc_expr(&n.callee, None);
            if let Ty::Fn(sig) = callee.inner() {
                let sig = (**sig).clone();
                if !sig.construct {
                    self.err(n.span, "this function has no construct signature");
                    return Ty::Error;
                }
                if sig.abstract_construct {
                    self.err(n.span, "an abstract constructor cannot be invoked");
                    return Ty::Error;
                }
                if callee.is_opt() {
                    if self.graph.unit(self.file).program.source_type.is_javascript() {
                        self.a.implied_present.insert(n.callee.node_id());
                    } else {
                        self.err(n.span, "this constructor may be null or undefined");
                    }
                }
                let (params, rest) = self.through_bound(&n.callee, &sig);
                self.tc_arguments(&n.arguments, n.span,
                    ArgumentTypes { params: &params, min_args: sig.min_args, rest },
                    "this constructor");
                return sig.ret;
            }
            if let Ty::Sum(_) = callee.inner()
                && let Some(members) = self.a.tagged_members(callee.inner())
                && !members.is_empty()
                && members.iter().all(|m| matches!(m, Ty::Fn(sig) if sig.construct && !sig.abstract_construct))
            {
                let mut parts = UnionParts::default();
                for m in members {
                    let Ty::Fn(sig) = m else { continue };
                    let (params, rest) = self.through_bound(&n.callee, &sig);
                    self.tc_arguments(
                        &n.arguments,
                        n.span,
                        ArgumentTypes { params: &params, min_args: sig.min_args, rest },
                        "this constructor",
                    );
                    self.collect_member(sig.ret.clone(), &mut parts);
                }
                return self.assemble_union(n.span, parts);
            }
            if self.is_any_node(n.callee.node_id(), &callee) {
                for arg in &n.arguments {
                    if let Some(e) = arg.as_expression() {
                        let t = self.tc_expr(e, None);
                        let _ = self.compatible(&t, &Ty::Unknown);
                    }
                }
                self.a.any_news.insert((self.scope, n.node_id()));
                return Ty::Any;
            }
            self.err(n.span, "this value has no construct signature");
            return Ty::Error;
        }
        // `new Box<string>(...)`, where the class the arguments name is built
        // here if this is the first time anything asked for it.
        let cname = match self.new_class(n) {
            Some(Some(k)) => k,
            Some(None) => return Ty::Error,
            None => match self.new_target(&n.callee, n.span) {
                Some(k) => k,
                None => return Ty::Error,
            },
        };
        // An addon's class, which is constructed across the boundary: the
        // class value is a property of the exports and `new` is a call through
        // it, so none of the layout, the vtable or the instantiation list
        // below applies.
        if self.a.addon_classes.contains_key(&cname) {
            let own = self.a.addon_classes.clone();
            let params: Vec<Ty> = self
                .a
                .classes
                .get(&cname)
                .and_then(|ci| ci.ctor.clone())
                .unwrap_or_default()
                .iter()
                .map(|p| crate::infer::decl::addon_ty(p, &own))
                .collect();
            let min = self.a.classes.get(&cname).map(|ci| ci.ctor_min).unwrap_or(0);
            if n.arguments.len() < min || n.arguments.len() > params.len() {
                self.err(
                    n.span,
                    format!(
                        "`new {cname}` expects {}..{} argument(s), got {}",
                        min,
                        params.len(),
                        n.arguments.len()
                    ),
                );
            }
            for (arg, want) in n.arguments.iter().zip(&params) {
                if let Some(e) = arg.as_expression() {
                    let got = self.tc_expr(e, Some(want));
                    self.check_assign(e.span(), &got, want);
                }
            }
            return Ty::Addon(cname);
        }
        // Every construction site, for the analysis that turns a hierarchy
        // with one concrete member into a direct call.
        self.constructed(&cname);
        // A class with a member nobody wrote a body for has nothing to put in
        // that vtable slot, so it cannot be made. `abstract` is the usual way
        // to arrive here and the message says which member is missing, because
        // the other way is a subclass that forgot one.
        if let Some(ci) = self.a.classes.get(&cname)
            && let Some(missing) = ci.abstract_members.first().map(|m| m.name().to_string())
        {
            let msg = if ci.is_abstract {
                format!(
                    "`{cname}` is abstract and cannot be constructed; `{missing}` has no body"
                )
            } else {
                format!(
                    "`{cname}` cannot be constructed: it inherits `{missing}` with no body, \
                     so write one or declare the class `abstract`"
                )
            };
            self.err(n.span, msg);
            return Ty::Class(cname);
        }
        // The synthesised `AggregateError` takes the errors first and then
        // what `Error` takes, which its inherited constructor does not say.
        if cname == "AggregateError" && self.a.builtin_error {
            let errors = Ty::Array(Arc::new(Ty::Class("Error".into())));
            let tail = self.a.classes.get("Error").and_then(|c| c.ctor.clone()).unwrap_or_default();
            let mut wants = vec![errors];
            wants.extend(tail);
            if n.arguments.is_empty() || n.arguments.len() > wants.len() {
                self.err(n.span, format!("`AggregateError` takes 1 to {} argument(s)", wants.len()));
            }
            for (arg, want) in n.arguments.iter().zip(&wants) {
                if let Some(e) = arg.as_expression() {
                    let got = self.tc_expr(e, Some(want));
                    self.check_assign(e.span(), &got, want);
                }
            }
            return Ty::Class("AggregateError".into());
        }
        // Named refusals rather than the generic `has_surface` one below, so
        // that the type is right while the member is missing: a program that
        // writes `new DataView(b).getInt32(0)` is told `getInt32` is not built
        // rather than that a `number` has no such member.
        // `new WASI({ version, args, env, preopens, returnOnExit })`. The
        // options are node's own, and each is checked here because what a
        // module can reach is decided by them: `preopens` is the sandbox.
        // A class the program declared wins its name, exactly as it does in a
        // type annotation. The arms below are what a program that declared
        // none reaches, and reading them first made every builtin name
        // unusable as a class of one's own.
        if self.a.classes.contains_key(&cname) {
            return self.tc_new_class(cname, n);
        }
        if cname == "WASI" {
            self.tc_wasi_options(n);
            return Ty::Wasi;
        }
        if cname == "ArrayBuffer" {
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Num));
                    if got.inner() != &Ty::Num {
                        self.err(e.span(), format!("`new ArrayBuffer` takes a length; this is a {}", self.a.show(&got)));
                    }
                }
                None => self.err(n.span, "`new ArrayBuffer` needs a length"),
            }
            // `maxByteLength` is what makes a buffer resizable, and there is
            // no other spelling of it: a buffer without one is fixed and
            // `resize` on it is a `TypeError`.
            if let Some(opts) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.check_num_options(opts, &["maxByteLength"], "new ArrayBuffer");
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new ArrayBuffer` takes a length and its options, and nothing after them");
            }
            return Ty::ArrayBuffer;
        }
        // `new SharedArrayBuffer(n)`. Fixed length, so there is no options bag
        // and `growable` is the one option node has: what it would need is a
        // list of views two threads walk while a third appends, which is a
        // lock `runtime/arraybuffer.c` does not have.
        if cname == "SharedArrayBuffer" {
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Num));
                    if got.inner() != &Ty::Num {
                        self.err(
                            e.span(),
                            format!(
                                "`new SharedArrayBuffer` takes a length; this is a {}",
                                self.a.show(&got)
                            ),
                        );
                    }
                }
                None => self.err(n.span, "`new SharedArrayBuffer` needs a length"),
            }
            if let Some(opts) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.check_num_options(opts, &["maxByteLength"], "new SharedArrayBuffer");
            }
            if n.arguments.len() > 2 {
                self.err(
                    n.span,
                    "`new SharedArrayBuffer` takes a length and its options, and nothing after them",
                );
            }
            return Ty::SharedArrayBuffer;
        }
        // `new Array<T>(n)`, which is how a program asks for a payload of a
        // length instead of growing one a push at a time. `Canvas` in
        // `lib/@ferrits/tui/` is what wanted it: a braille grid is one allocation whose
        // size the constructor already knows, and reaching it through `push`
        // meant a dozen reallocations per chart.
        //
        // The slots hold the element type's zero rather than holes. That is not
        // a new divergence: this payload is dense, so `a[2] = 9` on an empty
        // array already answers 0 for `a[0]`, and
        // `tests/divergent/array_holes.ts` says why a number has no bit
        // pattern left to mean "no value".
        // `new String(v)`, a `String` object: the string `v` converts to,
        // under a header that says it is an object. It is a `string` to every
        // string operation, which is what `tsc` lets it be used as.
        if cname == "String" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                self.tc_expr(e, None);
            }
            if !self.a.string_objects {
                self.err(n.span, "`new String` is in a file the scan for it did not read");
                return Ty::Error;
            }
            return Ty::Str;
        }
        if cname == "Array" {
            return self.tc_array_ctor(n.span, n.type_arguments.as_deref(), &n.arguments, hint);
        }
        // `new tty.WriteStream(fd)` and `new tty.ReadStream(fd)`.
        //
        // Both answer the one stream type, which is the same object node gives
        // `process.stdout` and `process.stdin` when those are terminals. Node
        // has two classes because its writable and readable halves are
        // different machinery; here they are one descriptor with the whole
        // surface on it, which is a surface excess the contract allows and a
        // second builtin type it does not need.
        if cname == "WriteStream" || cname == "ReadStream" {
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Num));
                    if got.inner() != &Ty::Num {
                        self.err(
                            e.span(),
                            format!(
                                "`new tty.{cname}` takes a descriptor; this is a {}",
                                self.a.show(&got)
                            ),
                        );
                    }
                }
                None => self.err(n.span, format!("`new tty.{cname}` needs a descriptor")),
            }
            if n.arguments.len() > 1 {
                self.err(n.span, format!("`new tty.{cname}` takes a descriptor and nothing after it"));
            }
            return Ty::Stdio;
        }
        if cname == "DataView" {
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, None);
                    if !self.a.is_array_buffer_like(&got) {
                        self.err(e.span(), format!("`new DataView` takes an `ArrayBufferLike`; this is a {}", self.a.show(&got)));
                    }
                }
                None => self.err(n.span, "`new DataView` needs an `ArrayBuffer`"),
            }
            for i in 1..3 {
                let Some(a) = n.arguments.get(i).and_then(|a| a.as_expression()) else { continue };
                let t = self.tc_expr(a, Some(&Ty::Num));
                self.check_assign(a.span(), &t, &Ty::Num);
            }
            if n.arguments.len() > 3 {
                self.err(n.span, "`new DataView` takes a buffer, an offset and a length, and nothing after them");
            }
            return Ty::DataView;
        }
        if cname == "Promise" {
            let t = match &n.type_arguments {
                Some(a) => self.resolve(&a.params[0]),
                // `const p: Promise<number> = new Promise((res) => res(1))`
                // writes the type once, on the binding, which is where `tsc`
                // reads it from too. Without it the executor's `resolve` took
                // a `void` and the call inside it was an error naming a type
                // the program never wrote, so every one of these had to
                // repeat itself as `new Promise<number>`.
                None => match hint.map(Ty::inner) {
                    Some(Ty::Promise(inner)) => (**inner).clone(),
                    Some(Ty::Awaitable(inner)) => (**inner).clone(),
                    Some(other) if self.in_async && !matches!(other, Ty::Void | Ty::Never | Ty::Error) => {
                        other.clone()
                    }
                    _ => Ty::Void,
                },
            };
            // A `Promise<void>` settles with a value a call may leave out
            // rather than with no value at all, which is one parameter of the
            // promise's own type and a minimum of none. Declaring no parameter
            // made `resolve(undefined)` an arity error where tsc accepts it,
            // and that is the shape every `Promise<void>` helper written over a
            // callback takes:
            // `new Promise<void>((done) => rs.on("end", () => done(undefined)))`.
            let resolve = if t == Ty::Void {
                Ty::Fn(Arc::new(crate::ty::FnTy::with_rest(
                    vec![Ty::Void],
                    Ty::Void,
                    0,
                    false,
                )))
            } else {
                Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![t.clone()], Ty::Void)))
            };
            // An executor may take `reject` as well. A lambda that only names
            // `resolve` still satisfies this, because a function of fewer
            // parameters is assignable to one of more; the lowering passes as
            // many arguments as the executor actually declares, since a
            // closure is called through a pointer and handing it one more than
            // it takes is undefined.
            // `reject` takes any reason, which node's does, and a handler
            // reads it back out of the `unknown` it travels as.
            let reject = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Void)));
            let exec = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![resolve, reject], Ty::Void)));
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&exec));
                    self.check_assign(e.span(), &got, &exec);
                }
                None => self.err(n.span, "`new Promise` needs an executor"),
            }
            return Ty::Promise(Arc::new(t));
        }
        // `new Worker("./work.ts")`, which names an entry point this binary
        // already has rather than a file something goes and loads.
        //
        // Written at the `new`, the loader resolved the file while it was
        // walking imports. Handed over as a value, it is one of the files the
        // program names with `new URL("./w.ts", import.meta.url)`, each
        // compiled as an entry point, and which one is settled while the
        // program runs. Either way the worker has its own instance of every
        // module it imports, one this program's start-up evaluates as well
        // included, so nothing about the file is left to refuse here.
        if cname == "Worker" {
            // What crosses this worker's port, which `src/infer/ports.rs` read
            // off the annotation on the `message` listener at each end. A
            // worker whose file is a value is any of them, and says nothing.
            let mut ty = Ty::worker(Ty::UNPAIRED, Ty::UNPAIRED);
            let entry = self.graph.worker_entry(self.file, n);
            if let Some(f) = entry {
                ty = self.a.worker_ty(f);
            }
            match (crate::loader::worker_arg_of(n), n.arguments.first().and_then(|a| a.as_expression())) {
                (Some((spec, span, _)), _) => {
                    if entry.is_none() {
                        self.err(span, format!("`{spec}` is not a file"));
                    }
                }
                (None, Some(e)) => {
                    let got = self.tc_expr(e, None);
                    if !matches!(got.inner(), Ty::Url | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                        self.err(
                            e.span(),
                            format!(
                                "a worker's file is a path or a `file:` URL, and this is a `{}`",
                                self.a.show(&got)
                            ),
                        );
                    } else if !self.graph.workers_by_value || self.graph.worker_table().is_empty() {
                        self.err(
                            e.span(),
                            "this worker's file is a value, and a worker runs a file compiled into \
                             this binary: one the program names as `new URL(\"./w.ts\", \
                             import.meta.url)`, which nothing here does",
                        );
                    }
                }
                (None, None) => self.err(n.span, "`new Worker` needs the file the worker runs"),
            }
            if let Some(opts) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.tc_worker_options(opts);
            }
            if n.arguments.len() > 2 {
                self.err(
                    n.span,
                    "`new Worker` takes the file and its options: `env`, `stdio`, \
                     `resourceLimits` and the rest of node's are declared and not built",
                );
            }
            return ty;
        }
        // `new MessageChannel()`: two ports joined to each other with no
        // thread between them. The pair it carries is read off the annotation
        // on each end's `message` listener, exactly as a worker's is, and is
        // keyed by this expression because a channel has no file to key it by.
        if cname == "MessageChannel" {
            if !n.arguments.is_empty() {
                self.err(n.span, "`new MessageChannel` takes no arguments");
            }
            return self.a.channel_ty(n.node_id());
        }
        if cname == "AbortController" {
            if !n.arguments.is_empty() {
                self.err(n.span, "`new AbortController` takes no arguments");
            }
            return Ty::Controller;
        }
        // `new WebAssembly.Memory({ initial, maximum, shared })`, the
        // descriptor written out here so the pages are numbers the builder
        // reads: a memory a program makes is what a module imports through
        // a source file's export.
        if cname == "WebAssembly.Memory" {
            let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) else {
                self.err(n.span, "`new WebAssembly.Memory` takes a descriptor: `{ initial, maximum }`");
                return Ty::WasmMemory;
            };
            let Expression::ObjectExpression(o) = unparen(e) else {
                self.err(e.span(), "a `WebAssembly.Memory` descriptor has to be written out here, as `{ initial: 1 }`");
                return Ty::WasmMemory;
            };
            let mut initial = false;
            let mut maximum = false;
            let mut shared = false;
            for p in &o.properties {
                let ObjectPropertyKind::ObjectProperty(p) = p else {
                    self.err(e.span(), "a `WebAssembly.Memory` descriptor with a spread in it cannot be read here");
                    continue;
                };
                let name = p.key.static_name().map(|n| n.to_string()).unwrap_or_default();
                match name.as_str() {
                    "initial" | "maximum" => {
                        let got = self.tc_expr(&p.value, Some(&Ty::Num));
                        if !got.inner().is_num() {
                            self.err(p.value.span(), format!("`{name}` is a number of pages; this is a {}", self.a.show(&got)));
                        }
                        if name == "initial" { initial = true } else { maximum = true }
                    }
                    "shared" => {
                        let got = self.tc_expr(&p.value, Some(&Ty::Bool));
                        if got.inner() != &Ty::Bool {
                            self.err(p.value.span(), "`shared` is a boolean");
                        }
                        shared = matches!(&p.value, Expression::BooleanLiteral(b) if b.value);
                    }
                    other => self.err(p.span, format!("`{other}` is not a `WebAssembly.Memory` descriptor field")),
                }
            }
            if !initial {
                self.err(e.span(), "a `WebAssembly.Memory` descriptor needs `initial`");
            }
            if shared && !maximum {
                self.err(e.span(), "a shared `WebAssembly.Memory` needs a `maximum`, as node requires");
            }
            return Ty::WasmMemory;
        }
        // `new TextDecoder(label, { fatal, ignoreBOM })`. The label is checked
        // at run time against the Encoding Standard's own table, because a
        // program may compute one; what is checked here is that it is a string
        // and that the options are the two flags the standard names.
        if cname == "TextDecoder" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let want = Ty::Str.opt();
                let got = self.tc_expr(e, Some(&want));
                let ok = got.refused()
                    || matches!(got, Ty::Undef | Ty::Void)
                    || (got.nullish().is_none_or(|n| !n.null)
                        && got.inner().widen_lits() == Ty::Str);
                if !ok {
                    self.err(e.span(), format!("a `TextDecoder` label is a string; this is a {}", self.a.show(&got)));
                }
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.check_dynamic_flag_options(e, &["fatal", "ignoreBOM"], "TextDecoder");
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new TextDecoder` takes a label and its options");
            }
            return Ty::TextDecoder;
        }
        // `new StringDecoder(encoding)`, whose one argument is node's own
        // label set. Which of them it is decides nothing here; the constructor
        // is what refuses a name node does not have, because node refuses it
        // at run time too and with a message this repeats.
        if cname == "StringDecoder" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, Some(&Ty::Str));
                if got.inner().widen_lits() != Ty::Str {
                    self.err(
                        e.span(),
                        format!(
                            "a `StringDecoder` encoding is a string; this is a {}",
                            self.a.show(&got)
                        ),
                    );
                }
            }
            if n.arguments.len() > 1 {
                self.err(n.span, "`new StringDecoder` takes an encoding and nothing else");
            }
            return Ty::StringDecoder;
        }
        // `new AsyncLocalStorage<T>()`, whose store type is what it carries.
        // Written as a type argument or read off the annotation on the
        // binding; there is nothing else it could come from, an empty
        // constructor having no value to infer one from.
        if cname == "AsyncLocalStorage" {
            if !n.arguments.is_empty() {
                self.err(n.span, "`new AsyncLocalStorage` takes no arguments");
            }
            let store = match &n.type_arguments {
                Some(a) => self.resolve(&a.params[0]),
                None => match hint.map(Ty::inner) {
                    Some(Ty::AsyncLocalStorage(v)) => (**v).clone(),
                    _ => {
                        self.err(
                            n.span,
                            "`new AsyncLocalStorage` needs the type of its store, either as `new AsyncLocalStorage<T>()` or from the annotation on what it is assigned to",
                        );
                        Ty::Void
                    }
                },
            };
            // A context frame holds its value through the counting operations
            // for its type, and a `number` has none: it is eight bytes of
            // double rather than a pointer. That is not a reason to refuse
            // one, the bits fitting the slot exactly and nothing there ever
            // dereferencing a value, so a `number` store has three helpers of
            // its own. What is left is the types that are neither, a
            // `boolean` among them: those are narrower than the word and
            // would need the box an optional over one already is.
            if !store.is_ptr() && store != Ty::Void && store.inner() != &Ty::Num {
                self.err(
                    n.span,
                    format!(
                        "an `AsyncLocalStorage` here stores a value held as a pointer, and `{}` is not one; wrap it in an object",
                        self.a.show(&store)
                    ),
                );
            }
            return Ty::AsyncLocalStorage(Arc::new(store));
        }
        // `new AsyncResource(name)`, whose name is a label node reports to its
        // hooks. There are no hooks here, so it is checked and dropped: what
        // the resource carries is the context it was made in.
        if cname == "AsyncResource" {
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Str));
                    if !matches!(got.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                        self.err(
                            e.span(),
                            format!(
                                "an `AsyncResource` name is a string; this is a {}",
                                self.a.show(&got)
                            ),
                        );
                    }
                }
                None => self.err(n.span, "`new AsyncResource` needs a name"),
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.check_flag_options(e, &["requireManualDestroy"], "AsyncResource");
            }
            return Ty::AsyncResource;
        }
        // `new Blob(parts, { type })`. The parts are an array whose elements
        // are all strings, all bytes or all blobs; node's own type allows the
        // three mixed in one array, and that is a union this compiler does not
        // have, so a mixed literal is refused where it is written.
        // `new File(parts, name, { type, lastModified })`, which is a blob
        // with two more things said about it. The parts are the blob's three
        // element types, and the name is required where a blob's options are
        // not: the standard puts it second and makes it mandatory.
        if cname == "File" {
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, None);
                    let ok = match got.inner() {
                        Ty::Array(el) => matches!(
                            el.inner(),
                            Ty::Str
                                | Ty::StrLit(_)
                                | Ty::StrSet(_)
                                | Ty::TypedArray(_)
                                | Ty::Blob
                                | Ty::File
                        ),
                        _ => false,
                    };
                    if !ok {
                        self.err(
                            e.span(),
                            format!(
                                "`new File` takes an array of strings, of bytes or of \
                                 blobs, and this is a `{}`",
                                self.a.show(&got)
                            ),
                        );
                    }
                }
                None => self.err(n.span, "`new File` needs its parts"),
            }
            match n.arguments.get(1).and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Str));
                    self.check_assign(e.span(), &got, &Ty::Str);
                }
                None => self.err(n.span, "`new File` needs a name"),
            }
            if let Some(e) = n.arguments.get(2).and_then(|a| a.as_expression()) {
                self.check_options(
                    e,
                    &[("type", Ty::Str), ("lastModified", Ty::Num)],
                    "new File",
                );
            }
            if n.arguments.len() > 3 {
                self.err(n.span, "`new File` takes its parts, its name and its options");
            }
            return Ty::File;
        }
        if cname == "Blob" {
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, None);
                    let ok = match got.inner() {
                        Ty::Array(el) => matches!(
                            el.inner(),
                            Ty::Str
                                | Ty::StrLit(_)
                                | Ty::StrSet(_)
                                | Ty::TypedArray(_)
                                | Ty::Blob
                                | Ty::File
                        ),
                        _ => false,
                    };
                    if !ok {
                        self.err(
                            e.span(),
                            format!(
                                "`new Blob` takes an array of strings, of bytes or of \
                                 blobs, and this is a `{}`",
                                self.a.show(&got)
                            ),
                        );
                    }
                }
                None => self.err(n.span, "`new Blob` needs its parts"),
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.check_str_options(e, &["type"], "new Blob");
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new Blob` takes its parts and its options");
            }
            return Ty::Blob;
        }
        // `new CompressionStream(format)` and its inverse, whose three format
        // names are the three framings a one-shot already takes: `gzip` is the
        // member with its header and trailer, `deflate` is the zlib wrapper
        // that node's name for it hides, and `deflate-raw` is neither.
        //
        // Both answer the `TransformStream<Uint8Array, Uint8Array>` this
        // compiler already has, so `readable`, `writable` and `pipeThrough`
        // are the members they already were. A format written out is settled
        // here; a computed one is read as the program runs, and a name neither
        // class has is node's `TypeError` there.
        if cname == "CompressionStream" || cname == "DecompressionStream" {
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Str));
                    self.check_assign(e.span(), &got, &Ty::Str);
                    // A name written out is settled here, and one neither
                    // class has, or the one this compiler does not build, is
                    // refused here rather than thrown as the program runs.
                    if matches!(e.without_parentheses(), Expression::StringLiteral(_)) && compression_format(e).is_none() {
                        let why = if written_name(e).as_deref() == Some("brotli") {
                            "; brotli is a second library and a second format, and is not built"
                        } else {
                            ""
                        };
                        self.err(e.span(), format!("`new {cname}` takes \"gzip\", \"deflate\" or \"deflate-raw\"{why}"));
                    }
                }
                None => self.err(n.span, format!("`new {cname}` needs its format")),
            }
            if n.arguments.len() > 1 {
                self.err(n.span, format!("`new {cname}` takes a format and nothing else"));
            }
            let bytes = Ty::TypedArray(crate::ty::Prim::U8);
            return Ty::TransformStream(Arc::new(bytes.clone()), Arc::new(bytes));
        }
        // `new EventTarget()`, `new Event(type, { bubbles, cancelable })` and
        // `new CustomEvent(type, { detail, ... })`.
        //
        // The three are globals in node rather than exports of `node:events`,
        // which is what `MODULE_CLASSES` says of them, so a program writes
        // them without importing anything.
        if cname == "EventTarget"
            || cname == "Event"
            || cname == "CustomEvent"
            || cname == "ErrorEvent"
            || cname == "CloseEvent"
            || cname == "MessageEvent"
        {
            let ty = self.tc_event_constructor(&cname, &n.arguments, n.span);
            if cname == "MessageEvent" {
                if let Some(a) = &n.type_arguments
                    && let Some(p) = a.params.first()
                {
                    return Ty::PortEvent(Arc::new(self.resolve(p)));
                }
                return match hint.map(Ty::inner) {
                    Some(Ty::MessageEvent | Ty::Event) => Ty::MessageEvent,
                    Some(Ty::PortEvent(t)) => Ty::PortEvent(Arc::clone(t)),
                    _ => Ty::PortEvent(Arc::new(Ty::Unknown)),
                };
            }
            return ty;
        }
        // `new WebSocket(url)` and `new WebSocket(url, protocol)`. Node's
        // second argument is a string or a list of them; one is taken here and
        // a list is refused by name, because choosing between offered
        // subprotocols is a decision this runtime has no way to be told.
        if cname == "WebSocket" {
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Str));
                    if !matches!(got.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                        self.err(
                            e.span(),
                            format!(
                                "a `WebSocket` URL is a string; this is a {}",
                                self.a.show(&got)
                            ),
                        );
                    }
                }
                None => self.err(n.span, "`new WebSocket` needs a URL"),
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, Some(&Ty::Str));
                if !matches!(got.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
                    self.err(
                        e.span(),
                        format!(
                            "`new WebSocket`'s second argument is one subprotocol, as a string; a list of them is not built, because choosing between them is a decision this runtime cannot be told, and this is a {}",
                            self.a.show(&got)
                        ),
                    );
                }
            }
            // The third argument is `ws`'s options rather than the Web
            // standard's, which has none: a `wss` client that has to trust a
            // certificate it was handed has no other way to say so. Only the
            // three a connection needs are read, and the lowering is what
            // refuses a name this does not implement.
            if let Some(e) = n.arguments.get(2).and_then(|a| a.as_expression()) {
                self.tc_expr(e, None);
            }
            if n.arguments.len() > 3 {
                self.err(
                    n.span,
                    "`new WebSocket` takes a URL, one subprotocol and its options",
                );
            }
            return Ty::WebSocket;
        }
        // `new WebSocketServer({ port })`, which is the `ws` package's shape and
        // the one a WebSocket program in node is written against.
        //
        // Four of `ws`'s options are built and the rest are refused by name.
        // Two of those refusals are worth the sentence they cost: `server`
        // attaches to an HTTP server the program already has, which is a
        // second owner for one listening descriptor, and `verifyClient` is a
        // callback that may reject a handshake, which is a second shape for
        // what `path` decides here. Both are honest gaps rather than options
        // quietly ignored.
        if cname == "WebSocketServer" {
            // Every option `ws` documents, and the four that are refused
            // carry the reason rather than being dropped.
            const BUILT: &[&str] = &[
                "allowSynchronousEvents",
                "perMessageDeflate",
                "autoPong",
                "backlog",
                "clientTracking",
                "closeTimeout",
                "handleProtocols",
                "host",
                "maxBufferedChunks",
                "maxFragments",
                "maxPayload",
                "path",
                "port",
                "server",
                "skipUTF8Validation",
                "verifyClient",
            ];
            const WHY: &[(&str, &str)] = &[
                ("noServer", "a server that binds nothing is only useful with \
                  `handleUpgrade`, which takes the `Duplex` node's `upgrade` \
                  event hands over; this one hands over a `WebSocket`, so \
                  there is no socket of that shape to pass it. Several \
                  `{ server, path }` servers on one `http.Server` are what \
                  `noServer` routes between, and they are built"),
                ("WebSocket", "the socket a connection answers is a builtin \
                  type rather than a class, so there is nothing to extend and \
                  nothing to name here"),
            ];
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(Expression::ObjectExpression(o)) => {
                    for p in &o.properties {
                        let ObjectPropertyKind::ObjectProperty(p) = p else {
                            self.err(n.span, "`new WebSocketServer` takes no spread");
                            continue;
                        };
                        let Some(name) = p.key.static_name() else {
                            self.err(n.span, "a `WebSocketServer` option's name has to be written out");
                            continue;
                        };
                        if let Some((_, why)) = WHY.iter().find(|(k, _)| *k == name.as_ref()) {
                            self.err(
                                p.value.span(),
                                format!("`new WebSocketServer` does not take `{name}`: {why}"),
                            );
                            continue;
                        }
                        let want = match name.as_ref() {
                            "backlog" | "closeTimeout" | "maxBufferedChunks"
                            | "maxFragments" | "maxPayload" | "port" => Ty::Num,
                            "allowSynchronousEvents" | "autoPong"
                            | "clientTracking" | "skipUTF8Validation" => Ty::Bool,
                            // `ws` takes `true` or an object of parameters.
                            // The object is read where it is written, exactly
                            // as `new WebSocket`'s options are, so the
                            // lowering is what refuses a name it does not
                            // know rather than a type here.
                            "perMessageDeflate" => {
                                match &p.value {
                                    Expression::ObjectExpression(_)
                                    | Expression::BooleanLiteral(_) => {
                                        self.tc_expr(&p.value, None);
                                    }
                                    other => {
                                        self.tc_expr(other, None);
                                        self.err(
                                            other.span(),
                                            "`perMessageDeflate` is `true` or its parameters \
                                             written out at the call, as \
                                             `{ threshold, serverNoContextTakeover, \
                                             clientNoContextTakeover, serverMaxWindowBits, \
                                             clientMaxWindowBits }`",
                                        );
                                    }
                                }
                                continue;
                            }
                            "host" | "path" => Ty::Str,
                            // `serve`'s, which takes a handshake before the
                            // handler sees it, or `node:http`'s and
                            // `node:https`'s, which are TypeScript and hand
                            // over their upgrades; either way pages and
                            // sockets share a port.
                            "server" => {
                                let got = self.tc_expr(&p.value, None);
                                let attaches = matches!(got.inner(), Ty::Class(c)
                                    if crate::infer::Infer::method_impls(&self.a, c, &crate::infer::VSlot::Method("_wsAttach".into())).len() == 1);
                                if !matches!(got.inner(), Ty::Server) && !attaches {
                                    self.err(
                                        p.value.span(),
                                        format!(
                                            "`new WebSocketServer`'s `server` is one this \
                                             program already has, from `http.createServer`, \
                                             `https.createServer` or `serve`; this is a `{}`",
                                            self.a.show(&got)
                                        ),
                                    );
                                }
                                continue;
                            }
                            // Which of the subprotocols a client offered this
                            // server takes. `ws` hands over a `Set` and takes
                            // `string | false`; this hands over the array a
                            // program iterates either way, and the empty
                            // string is what `false` means: no
                            // `Sec-WebSocket-Protocol` field at all.
                            "handleProtocols" => Ty::Fn(Arc::new(crate::ty::FnTy::new(
                                vec![Ty::Array(Arc::new(Ty::Str)), Ty::IncomingMessage],
                                Ty::Str,
                            ))),
                            // The gate a handshake passes, which is where
                            // authentication goes. `ws` passes
                            // `{ origin, secure, req }` and takes a boolean or
                            // a callback; the request is where the other two
                            // are read from, and a callback that may answer
                            // later is a second shape.
                            "verifyClient" => Ty::Fn(Arc::new(crate::ty::FnTy::new(
                                vec![Ty::IncomingMessage],
                                Ty::Bool,
                            ))),
                            _ => {
                                self.err(
                                    p.value.span(),
                                    format!(
                                        "`new WebSocketServer` has no `{name}` option; it takes {}",
                                        BUILT.join(", ")
                                    ),
                                );
                                continue;
                            }
                        };
                        let got = self.tc_expr(&p.value, Some(&want));
                        self.check_assign(p.value.span(), &got, &want);
                    }
                }
                Some(e) => {
                    self.tc_expr(e, None);
                    self.err(
                        e.span(),
                        "`new WebSocketServer`'s options are written out at the call, as \
                         `{ port, host, path }`",
                    );
                }
                None => self.err(
                    n.span,
                    "`new WebSocketServer` needs a `port` to bind or a `server` whose \
                     upgrades to take",
                ),
            }
            if n.arguments.len() > 1 {
                self.err(n.span, "`new WebSocketServer` takes its options and nothing else");
            }
            // One or the other. A server that binds a port of its own and one
            // that takes another's upgrades are two objects, and a program
            // that wrote both meant one of them.
            if let Some(Expression::ObjectExpression(o)) =
                n.arguments.first().and_then(|a| a.as_expression())
            {
                let has = |k: &str| {
                    o.properties.iter().any(|p| match p {
                        ObjectPropertyKind::ObjectProperty(p) => {
                            p.key.static_name().is_some_and(|n| n == k)
                        }
                        _ => false,
                    })
                };
                if has("server") && has("port") {
                    self.err(
                        n.span,
                        "`new WebSocketServer` takes `port` or `server` and not both: one \
                         binds a port of its own and the other takes the upgrades of a \
                         server the program already has",
                    );
                }
                if !has("server") && !has("port") {
                    self.err(
                        n.span,
                        "`new WebSocketServer` needs a `port` to bind or a `server` whose \
                         upgrades to take",
                    );
                }
            }
            return Ty::WsServer;
        }
        // `new Date()` is the clock, `new Date(ms)` an instant, `new Date(s)`
        // what `Date.parse` reads, `new Date(d)` a copy, and
        // `new Date(y, mo, ...)` a local civil time.
        if cname == "Date" {
            let n_args = n.arguments.len();
            if n_args == 1 {
                if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                    let got = self.tc_expr(e, Some(&Ty::Num));
                    if !self.a.date_value(&got) {
                        self.err(e.span(), format!("`new Date` takes a number of milliseconds, a string or a date; this is a {}", self.a.show(&got)));
                    }
                }
            } else {
                for arg in &n.arguments {
                    if let Some(e) = arg.as_expression() {
                        self.tc_expr(e, Some(&Ty::Num));
                    }
                }
                if n_args > 7 {
                    self.err(n.span, "`new Date` takes at most a year through milliseconds");
                }
            }
            return Ty::Date;
        }
        // `new Console(stdout, stderr)`. node also takes an options object;
        // that form needs `inspectOptions`, none of which are honoured, so it
        // is refused rather than accepted and ignored.
        if cname == "Console" {
            let n_args = n.arguments.len();
            if n_args == 0 || n_args > 2 {
                self.err(n.span, "`new Console` takes a stream to write to and optionally one for errors");
            }
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    let got = self.tc_expr(e, Some(&Ty::Stdio));
                    if got.inner() != &Ty::Stdio {
                        self.err(
                            e.span(),
                            format!("`new Console` takes a writable stream such as `process.stdout`; this is a {}", self.a.show(&got)),
                        );
                    }
                }
            }
            return Ty::Console;
        }
        if cname == "TextEncoder" {
            if !n.arguments.is_empty() {
                self.err(n.span, "`new TextEncoder` takes no arguments; it is always UTF-8");
            }
            return Ty::TextEncoder;
        }
        if cname == "Headers" {
            // An init written out at the call is read where it is written,
            // one `append` a name. Any other is a value the standard's three
            // forms cover, a `Headers`, a record or an array of pairs, and is
            // walked as the program runs.
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                if Self::written_out(e).is_some() {
                    self.tc_expr(e, None);
                } else {
                    self.headers_init_value(e, "the entries `new Headers` takes");
                }
            }
            if n.arguments.len() > 1 {
                self.err(n.span, "`new Headers` takes one argument");
            }
            return Ty::Headers;
        }
        // `new ReadableStream({ start, pull, cancel })`. The underlying source
        // is an object literal whose fields are functions, written out at the
        // call: the names are read here, so a field this does not have is an
        // error naming it, and each function is checked against the signature
        // the standard gives it.
        //
        // Bytes, because that is what a body is and what `enqueue` takes. A
        // stream of anything else would have to infer its element from the
        // source, which is a different question and not one anything asks yet.
        if cname == "ReadableStream" {
            let elem = self.chunk_arg(n, 0, "ReadableStream");
            let ctl = Ty::StreamController(Arc::new(elem.clone()));
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => self.stream_source(e, &ctl),
                None => self.err(
                    n.span,
                    "`new ReadableStream` needs a source here, as `{ pull(c) { ... } }`",
                ),
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.queuing_strategy(e);
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new ReadableStream` takes a source and a strategy, and nothing after them");
            }
            return Ty::ReadableStream(Arc::new(elem));
        }
        // The writable half, and the same shape: a literal of callbacks read at
        // the call, and a strategy whose high-water mark is what `desiredSize`
        // answers.
        if cname == "WritableStream" {
            let elem = self.chunk_arg(n, 0, "WritableStream");
            let ctl = Ty::WritableController;
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => self.stream_sink(e, &elem, &ctl),
                None => self.err(
                    n.span,
                    "`new WritableStream` needs a sink here, as `{ write(chunk) { ... } }`",
                ),
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.queuing_strategy(e);
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new WritableStream` takes a sink and a strategy, and nothing after them");
            }
            return Ty::WritableStream(Arc::new(elem));
        }
        // Bytes in and bytes out, for the same reason a `ReadableStream` is
        // bytes: a transform of anything else would have to infer both halves
        // from the transformer, which is a different question and not one
        // anything asks yet. The encoding streams are where a transform whose
        // halves differ comes from, and each of those is its own name.
        if cname == "TransformStream" {
            let takes = self.chunk_arg(n, 0, "TransformStream");
            let gives = self.chunk_arg(n, 1, "TransformStream");
            let ctl = Ty::TransformController(Arc::new(gives.clone()));
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => self.stream_transformer(e, &takes, &ctl),
                None => self.err(
                    n.span,
                    "`new TransformStream` needs a transformer here, as `{ transform(chunk, c) { ... } }`",
                ),
            }
            for i in 1..3 {
                if let Some(e) = n.arguments.get(i).and_then(|a| a.as_expression()) {
                    self.queuing_strategy(e);
                }
            }
            if n.arguments.len() > 3 {
                self.err(n.span, "`new TransformStream` takes a transformer and two strategies, and nothing after them");
            }
            return Ty::TransformStream(Arc::new(takes), Arc::new(gives));
        }
        // The decoder already in `runtime/encoding.c` with the chunked path
        // turned on, so the label and the two flags are checked exactly as
        // `new TextDecoder`'s are.
        // `new ReadableStreamDefaultReader(stream)` and its writable twin,
        // which the standard has beside `getReader` and `getWriter` and which
        // are the same call: taking one locks the stream either way.
        if cname == "ReadableStreamDefaultReader" || cname == "WritableStreamDefaultWriter" {
            let readable = cname == "ReadableStreamDefaultReader";
            let what = if readable { "ReadableStream" } else { "WritableStream" };
            let mut elem = Ty::TypedArray(crate::ty::Prim::U8);
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, None);
                    let ok = match (readable, got.inner()) {
                        (true, Ty::ReadableStream(t)) | (false, Ty::WritableStream(t)) => {
                            elem = (**t).clone();
                            true
                        }
                        _ => false,
                    };
                    if !ok {
                        self.err(e.span(), format!("`new {cname}` takes a `{what}`; this is a {}", self.a.show(&got)));
                    }
                }
                None => self.err(n.span, format!("`new {cname}` needs a `{what}` to lock")),
            }
            if n.arguments.len() > 1 {
                self.err(n.span, format!("`new {cname}` takes a stream and nothing else"));
            }
            return if readable {
                Ty::StreamReader(Arc::new(elem))
            } else {
                Ty::StreamWriter(Arc::new(elem))
            };
        }
        if cname == "TextDecoderStream" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, Some(&Ty::Str));
                self.check(e.span(), &got, &Ty::Str);
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.check_flag_options(e, &["fatal", "ignoreBOM"], "TextDecoderStream");
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new TextDecoderStream` takes a label and its options, and nothing after them");
            }
            return Ty::TextDecoderStream;
        }
        // `new URL(input, base)`, and the free-standing query it carries.
        // Both take strings and nothing else: the record and array-of-pairs
        // forms of a `URLSearchParams` init are arguments the table cannot
        // spell, and each says so by name.
        // A pattern built at run time, which is the one `new` that answers a
        // type the compiler otherwise only makes from a literal. A pattern
        // written down is still compiled where it is written; this is the case
        // that could not be, and the reason `grep` can be written here at all.
        if cname == "RegExp" {
            for i in 0..2 {
                if let Some(e) = n.arguments.get(i).and_then(|a| a.as_expression()) {
                    // The first may be a pattern written down, which is what
                    // `new RegExp(/x/, "g")` is; the flags are always a string.
                    if i == 0 && matches!(e, Expression::RegExpLiteral(_)) {
                        self.tc_expr(e, None);
                        continue;
                    }
                    let got = self.tc_expr(e, Some(&Ty::Str));
                    if got.refused() {
                        continue;
                    }
                    let ok = matches!(got.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
                        || (i == 0 && !got.is_opt() && matches!(got.inner(), Ty::RegExp | Ty::Regex))
                        || (i == 1 && matches!(got, Ty::Undef));
                    if !ok {
                        self.err(
                            e.span(),
                            format!("`new RegExp` takes strings here; this is a {}", self.a.show(&got)),
                        );
                    }
                }
            }
            // A pattern and flags that are both known here are as static as a
            // literal, so they are parsed and compiled now rather than parsed
            // again every time the program runs. What that buys is the emitted
            // matcher instead of a walk of a tree, and a pattern this compiler
            // cannot match becomes an error at the constructor rather than a
            // `SyntaxError` when it is reached.
            if let Some((src, flags, span)) = self.static_pattern(n) {
                match crate::regex::parse(&src, &flags) {
                    Ok(re) => {
                        let i = self.intern_regex(re);
                        self.a.regex_at.insert(n.node_id(), i);
                    }
                    Err(msg) => {
                        self.err(span, format!("this pattern is not supported: {msg}"));
                    }
                }
            }
            if n.arguments.is_empty() {
                self.err(n.span, "`new RegExp` needs a pattern");
            }
            if n.arguments.len() > 2 {
                self.err(
                    n.span,
                    format!(
                        "`new RegExp` takes a pattern and its flags, and was given {}",
                        n.arguments.len()
                    ),
                );
            }
            return Ty::RegExp;
        }
        // `new DatabaseSync(path, options)`. The options are read here rather
        // than lowered as a value, for the reason every options bag in this
        // compiler is: a shape is interned per program, so the table cannot
        // spell one, and reading the literal is what turns an option node does
        // not have into an error naming it.
        // `new DynamicLibrary(path)`, which is `dlopen` without the
        // definitions: the symbols are resolved by `getFunction` afterwards.
        if cname == "DynamicLibrary" {
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Str));
                    let ok = matches!(
                        got.inner(),
                        Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Null
                    ) && !got.nullish().is_some_and(|x| x.undef);
                    if !ok {
                        self.err(
                            e.span(),
                            format!(
                                "`new DynamicLibrary` takes a path or `null` for this \
                                 image; this is a {}",
                                self.a.show(&got)
                            ),
                        );
                    }
                }
                None => self.err(n.span, "`new DynamicLibrary` needs a path to open"),
            }
            if n.arguments.len() > 1 {
                self.err(n.span, "`new DynamicLibrary` takes a path and nothing else");
            }
            return Ty::Library;
        }
        if cname == "DatabaseSync" || cname == "Database" {
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Str));
                    if got.inner() != &Ty::Str {
                        self.err(
                            e.span(),
                            format!(
                                "`new DatabaseSync` takes a path or `\":memory:\"`; this is a {}",
                                self.a.show(&got)
                            ),
                        );
                    }
                }
                None => self.err(n.span, "`new DatabaseSync` needs a path to open"),
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.check_flag_options(
                    e,
                    &["open", "readOnly", "allowExtension", "enableForeignKeyConstraints",
                      "enableDoubleQuotedStringLiterals"],
                    "DatabaseSync",
                );
            }
            if n.arguments.len() > 2 {
                self.err(
                    n.span,
                    format!(
                        "`new DatabaseSync` takes a path and options and was given {}",
                        n.arguments.len()
                    ),
                );
            }
            return Ty::Database;
        }
        if cname == "SQL" {
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Str));
                    if got.inner() != &Ty::Str {
                        self.err(
                            e.span(),
                            format!(
                                "`new SQL` takes a `postgres://` connection string; this is a {}",
                                self.a.show(&got)
                            ),
                        );
                    }
                }
                None => self.err(n.span, "`new SQL` needs a connection string to open"),
            }
            // `{ max: n }`, written at the call and read there.
            //
            // How many connections there may be decides a struct's size and
            // one word of every plan, so it is a constant the compiler folds
            // rather than a value it reads: what reaches the runtime is a
            // number and never an object. Absent, it is one, which is exactly
            // what a program had before there was a pool.
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                match crate::build::lower::pg::max_of(e) {
                    Ok(_) => {}
                    Err(m) => self.err(e.span(), m),
                }
            }
            if n.arguments.len() > 2 {
                self.err(
                    n.span,
                    format!(
                        "`new SQL` takes a connection string and options, and was given {}",
                        n.arguments.len()
                    ),
                );
            }
            return Ty::Sql;
        }
        // What this construction's `resolvedOptions` will answer, recorded on
        // the way past: the shape of that record is decided by the options
        // written here, so the member reached on the value has to find its way
        // back to this node. `src/intl.rs` is the rule.
        if let Some(surface) = crate::intl::Surface::of(&cname) {
            let resolved = crate::intl::resolve(surface, n);
            let at = self.a.intl_opts.len() as u32;
            self.a.intl_opts.push(resolved);
            self.a.intl_at.insert(n.node_id(), at);
        }
        // `new Intl.NumberFormat(locales, options)`. The locale may be any
        // expression; the options have to be written at the call, which is
        // where they are read and folded. See `src/build/lower/intl.rs`.
        if cname == "Intl.NumberFormat" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, Some(&Ty::Str));
                if !self.is_intl_locales_arg(&got) {
                    self.err(
                        e.span(),
                        format!(
                            "`new Intl.NumberFormat` takes a locale tag or a list of them; this is a {}",
                            self.a.show(&got)
                        ),
                    );
                }
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.tc_expr(e, None);
            }
            if n.arguments.len() > 2 {
                self.err(
                    n.span,
                    format!(
                        "`new Intl.NumberFormat` takes a locale and options and was given {}",
                        n.arguments.len()
                    ),
                );
            }
            return Ty::NumberFormat;
        }
        if cname == "Intl.PluralRules" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, Some(&Ty::Str));
                if !self.is_intl_locales_arg(&got) {
                    self.err(
                        e.span(),
                        format!(
                            "`new Intl.PluralRules` takes a locale tag or a list of them; this is a {}",
                            self.a.show(&got)
                        ),
                    );
                }
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.tc_expr(e, None);
            }
            return Ty::PluralRules;
        }
        if cname == "Intl.ListFormat" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, Some(&Ty::Str));
                if !self.is_intl_locales_arg(&got) {
                    self.err(
                        e.span(),
                        format!(
                            "`new Intl.ListFormat` takes a locale tag or a list of them; this is a {}",
                            self.a.show(&got)
                        ),
                    );
                }
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.tc_expr(e, None);
            }
            return Ty::ListFormat;
        }
        // The three bound the same way, whose first argument is the same
        // question and whose second is read where it is written.
        for (name, ty) in [
            ("Intl.Collator", Ty::Collator),
            ("Intl.DurationFormat", Ty::DurationFormat),
            ("Intl.Locale", Ty::Locale),
            ("Intl.RelativeTimeFormat", Ty::RelativeFormat),
            ("Intl.DisplayNames", Ty::DisplayNames),
            ("Intl.DateTimeFormat", Ty::DateTimeFormat),
        ] {
            if cname != name {
                continue;
            }
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, Some(&Ty::Str));
                if !self.is_intl_locales_arg(&got) {
                    self.err(
                        e.span(),
                        format!(
                            "`new {name}` takes a locale tag or a list of them; this is a {}",
                            self.a.show(&got)
                        ),
                    );
                }
            }
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.tc_expr(e, None);
            }
            return ty;
        }
        if cname == "Intl.Segmenter" {
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, Some(&Ty::Str));
                if !self.is_intl_locales_arg(&got) {
                    self.err(
                        e.span(),
                        format!(
                            "`new Intl.Segmenter` takes a locale tag or a list of them; \
                             this is a {}",
                            self.a.show(&got)
                        ),
                    );
                }
            }
            // The granularity decides the record a segment is, so it is part
            // of the type rather than only of the object.
            let words = n
                .arguments
                .get(1)
                .and_then(|a| a.as_expression())
                .and_then(|e| match e {
                    Expression::ObjectExpression(o) => Some(o),
                    _ => None,
                })
                .is_some_and(|o| {
                    o.properties.iter().any(|p| match p {
                        oxc_ast::ast::ObjectPropertyKind::ObjectProperty(p) => {
                            p.key.static_name().as_deref() == Some("granularity")
                                && matches!(&p.value, Expression::StringLiteral(s) if s.value == "word")
                        }
                        _ => false,
                    })
                });
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.tc_expr(e, None);
            }
            return Ty::Segmenter(words);
        }
        if cname == "FormData" {
            for arg in &n.arguments {
                if let Some(expr) = arg.as_expression() { self.tc_expr(expr, None); }
            }
            if !n.arguments.is_empty() {
                self.err(n.span, "FormData from a DOM form is not available in this host");
            }
            return self.formdata_ty();
        }
        if cname == "URL" || cname == "URLSearchParams" {
            let most = if cname == "URL" { 2 } else { 1 };
            for i in 0..most {
                if let Some(e) = n.arguments.get(i).and_then(|a| a.as_expression()) {
                    let got = self.tc_expr(e, Some(&Ty::Str));
                    // A query's pairs may be given rather than parsed: the
                    // forms a header list is filled from, or another query.
                    let pairs = cname == "URLSearchParams"
                        && (got.inner() == &Ty::SearchParams || (got.inner() != &Ty::Headers && self.a.fills_headers(&got)));
                    if got.inner() != &Ty::Str && !pairs {
                        self.err(
                            e.span(),
                            format!("`new {cname}` takes a string here; this is a {}", self.a.show(&got)),
                        );
                    }
                }
            }
            if cname == "URL" && n.arguments.is_empty() {
                self.err(n.span, "`new URL` needs a URL to parse");
            }
            if n.arguments.len() > most {
                self.err(
                    n.span,
                    format!("`new {cname}` takes {most} argument(s) here and was given {}", n.arguments.len()),
                );
            }
            return if cname == "URL" { Ty::Url } else { Ty::SearchParams };
        }
        if cname == "TextEncoderStream" {
            if !n.arguments.is_empty() {
                self.err(n.span, "`new TextEncoderStream` takes no arguments; it is always UTF-8");
            }
            return Ty::TextEncoderStream;
        }
        if cname == "Request" {
            match n.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Str));
                    if !self.a.request_input(&got) && got != Ty::Error {
                        self.err(
                            e.span(),
                            format!(
                                "`new Request` takes a string, a `URL` or another `Request`, and this is a {}",
                                self.a.show(&got)
                            ),
                        );
                    }
                }
                None => self.err(n.span, "`new Request` needs a URL"),
            }
            // An init written out at the call is read where it is written,
            // exactly as `fetch`'s is; any other is a value whose members
            // the lowering reads off its layout.
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                if Self::written_out(e).is_some() {
                    self.tc_expr(e, None);
                } else {
                    let hint = self.platform_type("RequestInit", e.span());
                    let got = self.tc_expr(e, hint.as_ref());
                    self.init_value(e.span(), &got, "new Request", "{ method, headers, body }");
                }
            }
            return Ty::Request;
        }
        if cname == "Response" {
            // The body is whichever of the standard's kinds the type says,
            // and a union of them is told apart by its tag where it is built.
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, None);
                if let Some(member) = self.a.body_misfit(&got).filter(|m| *m != Ty::Error) {
                    let whole = self.a.show(&got).to_string();
                    let part = self.a.show(&member).to_string();
                    let of = if whole == part { String::new() } else { format!(", which this `{whole}` may be") };
                    self.err(
                        e.span(),
                        format!("`new Response` takes a string, bytes, an `ArrayBuffer`, a `Blob`, a `ReadableStream`, a `URLSearchParams`, a `FormData` or `null` as its body; a `{part}`{of} is not one it can hold"),
                    );
                }
            }
            // The init: written out at the call its names are read here, so
            // a misspelling is an error naming it; held in a value its
            // members are read as the program runs.
            if let Some(e) = n.arguments.get(1).and_then(|a| a.as_expression()) {
                self.response_init(e);
            }
            if n.arguments.len() > 2 {
                self.err(n.span, "`new Response` takes a body and an init, and nothing after them");
            }
            return Ty::Response;
        }
        if let Some(p) = crate::ty::Prim::from_name(&cname) {
            if !p.built() {
                self.err(
                    n.span,
                    format!(
                        "`new {}` is not built yet; `Uint8Array` is the width this compiler has",
                        p.name()
                    ),
                );
            }
            if let Some(e) = n.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(e, None);
                match got.inner() {
                    _ if self.a.is_array_buffer_like(&got) => {
                        // The offset and the length, each optional and
                        // each meaning something different when left off:
                        // no offset is zero and no length is a view that
                        // follows the buffer as it resizes.
                        for i in 1..3 {
                            let Some(a) = n.arguments.get(i).and_then(|a| a.as_expression())
                            else {
                                continue;
                            };
                            let t = self.tc_expr(a, Some(&Ty::Num));
                            self.check_assign(a.span(), &t, &Ty::Num);
                        }
                        if n.arguments.len() > 3 {
                            self.err(
                                n.span,
                                format!(
                                    "`new {}` over a buffer takes an offset and a length, and nothing after them",
                                    p.name()
                                ),
                            );
                        }
                    }
                    Ty::Num | Ty::Undef => {
                        if n.arguments.len() > 1 {
                            self.err(
                                n.span,
                                format!("`new {}` takes one argument with a length", p.name()),
                            );
                        }
                    }
                    // The values, converted at this width. node's third
                    // form, and the one a program writes when it has the
                    // numbers in hand.
                    Ty::Array(elem) if (elem.is_num() && !p.is_big()) || (elem.inner() == &Ty::BigInt && p.is_big()) => {
                        if n.arguments.len() > 1 {
                            self.err(
                                n.span,
                                format!("`new {}` over an array takes the array alone", p.name()),
                            );
                        }
                    }
                    Ty::Tuple(items)
                        if items.iter().all(|it| {
                            (it.is_num() && !p.is_big()) || (it.inner() == &Ty::BigInt && p.is_big())
                        }) =>
                    {
                        if n.arguments.len() > 1 {
                            self.err(
                                n.span,
                                format!("`new {}` over an array takes the array alone", p.name()),
                            );
                        }
                    }
                    Ty::TypedArray(_) => {
                        if n.arguments.len() > 1 {
                            self.err(n.span, format!("`new {}` over a typed array takes the array alone", p.name()));
                        }
                    }
                    _ => self.err(
                        e.span(),
                        format!(
                            "`new {}` takes a length, an `ArrayBuffer`, a `SharedArrayBuffer`, a typed array or a `{}[]`; this is a {got}",
                            p.name(), p.elem_ty()
                        ),
                    ),
                }
            }
            return Ty::TypedArray(p);
        }
        if cname == "AbortSignal" {
            self.err(
                n.span,
                "an `AbortSignal` comes from an `AbortController`; `new AbortSignal` is not constructible",
            );
            return Ty::Signal;
        }
        // A weak table is a strong one; see `src/api/weak.rs`.
        let cname = match cname.as_str() {
            "WeakMap" => "Map".to_string(),
            "WeakSet" => "Set".to_string(),
            _ => cname,
        };
        if cname == "Map" || cname == "Set" {
            let args: Vec<Ty> = match &n.type_arguments {
                Some(a) => a.params.iter().map(|p| self.resolve(p)).collect(),
                None => Vec::new(),
            };
            // What the entries are, where the program wrote them out. The type
            // arguments come first where there are any, because `new
            // Set<string>(["a"])` is the program saying what it wants; without
            // them the initialiser is the only thing that can say, and node's
            // own types infer from it the same way.
            let want = if cname == "Set" {
                args.first().map(|t| Ty::Set(Arc::new(t.clone())))
            } else if args.len() >= 2 {
                Some(Ty::Map(Arc::new(args[0].clone()), Arc::new(args[1].clone())))
            } else {
                None
            };
            // Failing both, the position the value is going into says it:
            // `const m: Map<string, V> = new Map()` writes the arguments once
            // rather than twice, and node's own types read it the same way.
            let want = want.or_else(|| self.map_or_set_from_hint(&cname, hint));
            // `new Map(xs.map((x) => [x.name, x]))` with nothing said about
            // it. The entries are inferred against the constructor's
            // signature, which reads `[x.name, x]` as a pair rather than an
            // array of their union, and that inference is the check stage's.
            // An initialiser that says nothing about its entries answers
            // `any` there, and what does is what is put into it later.
            let want = match (&want, n.arguments.first()) {
                (None, Some(_)) => {
                    let says = |t: &Ty| !matches!(t, Ty::Any | Ty::Error | Ty::Never);
                    self.checked_lowered(n.node_id(), n.span).filter(|t| match t {
                        Ty::Map(k, v) => says(k) && says(v),
                        Ty::Set(e) => says(e),
                        _ => false,
                    })
                }
                _ => want,
            };
            let mut init = None;
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    let hint = want.as_ref().map(Self::init_hint);
                    let got = self.tc_expr(e, hint.as_ref());
                    if init.is_none() {
                        init = Some((got, e.span()));
                    }
                }
            }
            if let Some(t) = want {
                if let Some((got, span)) = init {
                    self.check_init(&t, &got, span);
                }
                return t;
            }
            // No type arguments, so the initialiser is what says what this
            // holds. A refusal here names the member rather than answering a
            // collection of the wrong type.
            let Some((got, span)) = init else {
                // Nothing in it and nothing around it saying what it holds, so
                // what does is what is put into it later.
                let kind = if cname == "Set" { Empty::Set } else { Empty::Map };
                if let Some(t) = self.settled_container(n.node_id(), kind) {
                    return t;
                }
                // Match `tsc`'s unannotated `new Map()` -> `Map<any, any>` and
                // `new Set()` -> `Set<any>` when neither type arguments,
                // contextual hint, initializer, nor subsequent stores settle it.
                return if cname == "Set" {
                    Ty::Set(Arc::new(Ty::Any))
                } else {
                    Ty::Map(Arc::new(Ty::Any), Arc::new(Ty::Any))
                };
            };
            if cname == "Set" {
                return match got.inner() {
                    Ty::Array(e) | Ty::Iter(e) | Ty::Gen(e, ..) => Ty::Set(Arc::clone(e)),
                    Ty::Set(e) => Ty::Set(Arc::clone(e)),
                    Ty::Class(_) if let Some(e) = self.iterable_elem(&got) => Ty::Set(Arc::new(e)),
                    // A string is iterable and iterates by code point, so
                    // `new Set(".\\+*")` is the set of its characters. That is
                    // what node does and what the builder walks with
                    // `ts_str_chars`, the array `for...of` over a string
                    // already answers with.
                    Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Ty::Set(Arc::new(Ty::Str)),
                    other => {
                        self.err(
                            span,
                            format!("`new Set` reads its entries from an array, a string or another `Set`, not from `{}`", self.a.show(other)),
                        );
                        Ty::Set(Arc::new(Ty::Num))
                    }
                };
            }
            return match got.inner() {
                Ty::Array(e) | Ty::Iter(e) | Ty::Gen(e, ..) => match e.inner() {
                    Ty::Tuple(items) if items.len() == 2 => {
                        Ty::Map(Arc::new(items[0].clone()), Arc::new(items[1].clone()))
                    }
                    other => {
                        self.err(
                            span,
                            format!("`new Map` reads its entries from an array of `[key, value]` pairs, and this is an array of `{}`", self.a.show(other)),
                        );
                        Ty::Map(Arc::new(Ty::Str), Arc::new(Ty::Num))
                    }
                },
                Ty::Map(k, v) => Ty::Map(Arc::clone(k), Arc::clone(v)),
                other => {
                    self.err(
                        span,
                        format!("`new Map` reads its entries from an array of pairs or another `Map`, not from `{}`", self.a.show(other)),
                    );
                    Ty::Map(Arc::new(Ty::Str), Arc::new(Ty::Num))
                }
            };
        }
        if cname == "Array" {
            let elem = match &n.type_arguments {
                Some(a) => self.resolve(&a.params[0]),
                None => match hint.map(Ty::inner) {
                    Some(Ty::Array(el)) => (**el).clone(),
                    _ if self.graph.unit(self.file).program.source_type.is_javascript() => Ty::Any,
                    _ => Ty::Num,
                },
            };
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    self.tc_expr(e, Some(&Ty::Num));
                }
            }
            return Ty::Array(Arc::new(elem));
        }
        // The rest of the Streams Standard, named rather than unknown. A
        // program reaching for one is told what it is waiting on, which is the
        // difference between a gap and a typo.
        if let Some(why) = stream_not_built(&cname) {
            self.err(n.span, why.to_string());
            return Ty::Error;
        }
        // In JS units, `new Function(...)` compiles in CSP-enforced AOT mode:
        // it typechecks as an arbitrary callable and throws a runtime TypeError
        // matching browsers without `'unsafe-eval'`, letting `try { new Function(...) } catch {}`
        // feature-detection select the safe AOT fallback path.
        if cname == "Function" && self.graph.unit(self.file).program.source_type.is_javascript() {
            for arg in &n.arguments {
                if let Some(e) = arg.as_expression() {
                    self.tc_expr(e, None);
                }
            }
            return Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
        }
        if cname == "Proxy" {
            if n.arguments.len() != 2 {
                self.err(n.span, "`new Proxy` expects 2 arguments (target, handler)");
                for arg in &n.arguments {
                    if let Some(e) = arg.as_expression() {
                        self.tc_expr(e, None);
                    }
                }
                return Ty::Error;
            }
            let (Some(target_expr), Some(handler_expr)) = (
                n.arguments[0].as_expression(),
                n.arguments[1].as_expression(),
            ) else {
                self.err(n.span, "`new Proxy` arguments cannot be spreads");
                return Ty::Error;
            };
            let target_ty = self.tc_expr(target_expr, hint);
            let _ = self.compatible(&target_ty, &Ty::Unknown);
            let prop_ty = Ty::Sum(self.intern_sum(vec![Ty::Str, Ty::Symbol]));
            let get_ty = Ty::Fn(Arc::new(crate::ty::FnTy::new(
                vec![target_ty.clone(), prop_ty.clone(), Ty::Any],
                Ty::Unknown,
            )));
            let has_ty = Ty::Fn(Arc::new(crate::ty::FnTy::new(
                vec![target_ty.clone(), prop_ty.clone()],
                Ty::Bool,
            )));
            let set_ty = Ty::Fn(Arc::new(crate::ty::FnTy::new(
                vec![target_ty.clone(), prop_ty, Ty::Unknown, Ty::Any],
                Ty::Bool,
            )));
            let handler_shape = self.intern_shape(vec![
                Field { name: "get".into(), ty: get_ty.opt(), repr: Repr::F64, optional: true },
                Field { name: "has".into(), ty: has_ty.opt(), repr: Repr::F64, optional: true },
                Field { name: "set".into(), ty: set_ty.opt(), repr: Repr::F64, optional: true },
            ]);
            let handler_hint = Ty::Shape(handler_shape);
            let handler_ty = self.tc_expr(handler_expr, Some(&handler_hint));
            if let Ty::Shape(hs) | Ty::Iface(hs) = handler_ty.inner()
                && let Some(sh) = self.a.shapes.get(*hs as usize).cloned()
            {
                for trap in ["get", "has", "set"] {
                    if let Some((_, f)) = sh.field(trap) {
                        let _ = self.compatible(f.ty.inner(), &Ty::Unknown);
                    }
                }
            }
            if let Some(h) = hint
                && (matches!(h, Ty::Any | Ty::Unknown) || self.compatible(&target_ty, h))
            {
                return h.clone();
            }
            if let Ty::Shape(ts) = target_ty.inner()
                && self.a.shapes.get(*ts as usize).is_some_and(|sh| sh.fields.is_empty())
            {
                return Ty::Any;
            }
            return target_ty;
        }
        self.tc_new_class(cname, n)
    }

    /// `new C(...)` for a class the program declares.
    ///
    /// Split out so a class whose name a builtin also has can reach it before
    /// the arms above: `class Response {}` is that class and not the runtime's,
    /// which is the rule a type annotation follows too.
    fn tc_new_class(&mut self, cname: String, n: &'a NewExpression<'a>) -> Ty {
        let Some(info) = self.a.classes.get(&cname) else {
            if crate::api::has_surface(&cname) {
                self.err(n.span, format!("`{cname}` is declared but not implemented yet"));
            } else {
                self.err(n.span, format!("unknown class `{cname}`"));
            }
            return Ty::Error;
        };
        // A class over a runtime value that declares no constructor anywhere
        // takes what `new` of that value takes, which is where its
        // arguments go.
        if info.ctor.is_none()
            && let Some(native) = Self::native_of(&self.a, &cname)
        {
            self.tc_event_constructor(&native.to_string(), &n.arguments, n.span);
            return Ty::Class(cname);
        }
        let ctor_key = format!("ctor:{cname}");
        if self.probing && self.unsettled.contains(&ctor_key) {
            self.observe_arg_list(&ctor_key, &n.arguments);
            return Ty::Class(cname);
        }
        let params = info.ctor.clone().unwrap_or_default();
        let min = info.ctor_min;
        let rest = info.ctor_rest;
        let surface_required = info.constructor_surface.as_ref().map(crate::ty::FnTy::required_count);
        // A tuple spread is however many elements it has, so the arity is
        // counted after flattening rather than over the written arguments.
        let Some(flat) = self.flat_arguments(&n.arguments, n.span) else {
            return Ty::Class(cname);
        };
        // The signatures declared beside the constructor say which argument
        // lists `new X` accepts, exactly as a method's overloads do. The
        // implementation still governs what runs and the object's layout: its
        // parameter list is the union of theirs, so a call one of these
        // accepts is one it accepts too, and the arity below is the
        // implementation's own, which a matched signature has already
        // answered.
        let matched = self.ctor_overloads(&cname, &flat, n.span);
        let sig = ArgumentTypes { params: &params, min_args: min, rest };
        let fixed = sig.fixed_count();
        let unknown_len = flat.iter().any(|f| matches!(f, Flat::Rest(..)));
        let count: usize = flat
            .iter()
            .map(|f| match f {
                Flat::Rest(_, _, minimum) => *minimum,
                _ => 1,
            })
            .sum();
        let required = surface_required.map_or(sig.required_count(), |s| sig.required_count().min(s));
        if matched != Some(true) {
            if count < required {
                self.err(
                    n.span,
                    if let Some(max) = sig.maximum_count() {
                        format!(
                            "`new {cname}` expects {required}..{max} argument(s), got {count}"
                        )
                    } else {
                        format!(
                            "`new {cname}` expects at least {required} argument(s), got {count}"
                        )
                    },
                );
            } else if !unknown_len
                && let Some(max) = sig.maximum_count()
                && count > max
            {
                self.err(
                    n.span,
                    format!(
                        "`new {cname}` expects {required}..{max} argument(s), got {count}"
                    ),
                );
            }
        }
        for (i, arg) in flat.iter().enumerate() {
            let Some(want) = sig.argument_type(i).cloned() else { continue };
            match arg {
                Flat::Expr(e) => {
                    let got = self.tc_expr(e, Some(&want));
                    if !self.compatible(&got, &want)
                        && i < fixed
                        && let Some(annotation) = self.ctor_param_annotation(&cname, i)
                    {
                        self.refine_declared(annotation, e, &got, &want);
                    }
                    self.check(e.span(), &got, &want);
                }
                Flat::Spread(span, t) => self.check(*span, t, &want),
                Flat::Rest(span, t, _) => {
                    if !rest || i < fixed {
                        self.err(
                            *span,
                            "a spread argument must either have a tuple type or be passed to a rest parameter",
                        );
                    } else {
                        self.check(*span, t, &want);
                    }
                }
            }
        }
        Ty::Class(cname)
    }



    /// A call on a surface the table names, whether it was reached through a
    /// bare global, a namespace import, or a namespace inside a module.
    ///
    /// One place, because the three used to be three: the nested one answered
    /// the declared result and never ran the member's `from` rule, so
    /// `crypto.subtle.generateKey` was `void` where the same member reached
    /// through `import { subtle }` was the key pair.
    /// `Iterator.zip([xs, ys])` and `Iterator.zipKeyed({ a: xs, b: ys })`.
    ///
    /// One step of the walk is one value taken from each source, so what comes
    /// out is a position per source: a tuple for `zip` and an object of the
    /// same keys for `zipKeyed`. Both are read off the argument as it is
    /// written, which is what lets the ordinary form work: an array literal is
    /// a list of expressions of different types, and nothing but this says so.
    ///
    /// The walk stops at the shortest source, which is what the specification
    /// calls `mode: "shortest"` and is its default. The other two modes change
    /// what the result holds, `longest` admitting `undefined` in every
    /// position and `strict` throwing where the lengths disagree, so the
    /// options bag is refused by name rather than accepted and ignored.
    fn tc_zip(&mut self, c: &'a CallExpression<'a>, prop: &str, span: Span) -> Ty {
        if c.arguments.len() > 1 {
            self.err(
                span,
                format!(
                    "`Iterator.{prop}`'s options are not built: `longest` puts an `undefined` \
                     in every position and `strict` throws where the lengths disagree, and \
                     neither is the type this answers. The default, which stops at the \
                     shortest source, is what is built"
                ),
            );
        }
        let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) else {
            self.err(span, format!("`Iterator.{prop}` needs its sources"));
            return Ty::Error;
        };
        // What is written rather than how it is bracketed: the sources are read
        // off the syntax, so a pair of parentheses round them would otherwise
        // hide the literal and leave a value nothing could count.
        let arg = unparen(arg);
        // Each source typed on its own, which is the whole point of the arm:
        // a hint would join them and lose the position.
        let mut named: Vec<(String, Ty)> = Vec::new();
        let mut ok = true;
        let elem_of = |me: &mut Self, e: &'a Expression<'a>| -> Option<Ty> {
            let t = me.tc_expr(e, None);
            match t.inner() {
                Ty::Array(x) | Ty::Iter(x) | Ty::Set(x) => Some((**x).clone()),
                other => {
                    let shown = me.a.show(other).to_string();
                    me.err(e.span(), format!("`{shown}` is not something to zip"));
                    None
                }
            }
        };
        match (prop, arg) {
            ("zip", Expression::ArrayExpression(a)) => {
                for el in &a.elements {
                    let Some(e) = el.as_expression() else {
                        self.err(span, "`Iterator.zip` takes no spread");
                        ok = false;
                        continue;
                    };
                    match elem_of(self, e) {
                        Some(t) => named.push((String::new(), t)),
                        None => ok = false,
                    }
                }
            }
            ("zipKeyed", Expression::ObjectExpression(o)) => {
                for p in &o.properties {
                    let ObjectPropertyKind::ObjectProperty(p) = p else {
                        self.err(span, "`Iterator.zipKeyed` takes no spread");
                        ok = false;
                        continue;
                    };
                    let Some(name) = p.key.static_name().map(|n| n.to_string()) else {
                        self.err(span, "`Iterator.zipKeyed` needs its keys written out");
                        ok = false;
                        continue;
                    };
                    match elem_of(self, &p.value) {
                        Some(t) => named.push((name, t)),
                        None => ok = false,
                    }
                }
            }
            ("zip", other) => {
                // A value rather than a literal. A tuple says a position per
                // source and an array of arrays says one type for all of them,
                // which is what the specification answers for an iterable of
                // iterables.
                let t = self.tc_expr(other, None);
                match t.inner().clone() {
                    Ty::Tuple(items) => {
                        for (i, m) in items.iter().enumerate() {
                            match m.inner() {
                                Ty::Array(x) | Ty::Iter(x) | Ty::Set(x) => {
                                    named.push((String::new(), (**x).clone()));
                                }
                                _ => {
                                    let shown = self.a.show(m).to_string();
                                    self.err(
                                        other.span(),
                                        format!("position {i} of this is a `{shown}`, which is not something to zip"),
                                    );
                                    ok = false;
                                }
                            }
                        }
                    }
                    Ty::Array(inner) | Ty::Iter(inner) | Ty::Set(inner) => {
                        let Some(x) = inner.inner().clone().into_elem() else {
                            let shown = self.a.show(&inner).to_string();
                            self.err(
                                other.span(),
                                format!("`{shown}` is not something to zip"),
                            );
                            return Ty::Error;
                        };
                        return Ty::Iter(Arc::new(Ty::Array(Arc::new(x))));
                    }
                    _ => {
                        let shown = self.a.show(&t).to_string();
                        self.err(
                            other.span(),
                            format!(
                                "`Iterator.zip` takes an array of sources; a `{shown}` says \
                                 nothing about how many there are"
                            ),
                        );
                        return Ty::Error;
                    }
                }
            }
            (_, other) => {
                self.tc_expr(other, None);
                self.err(span, "`Iterator.zipKeyed` takes an object of sources written out");
                return Ty::Error;
            }
        }
        if !ok {
            return Ty::Error;
        }
        if prop == "zip" {
            let items: Vec<Ty> = named.into_iter().map(|(_, t)| t).collect();
            if items.is_empty() {
                self.err(span, "`Iterator.zip` with no sources has nothing to walk");
                return Ty::Error;
            }
            self.tuple_shape(&items);
            return Ty::Iter(Arc::new(Ty::tuple(items)));
        }
        if named.is_empty() {
            self.err(span, "`Iterator.zipKeyed` with no sources has nothing to walk");
            return Ty::Error;
        }
        let fields: Vec<Field> = named
            .into_iter()
            .map(|(name, ty)| Field { optional: false, name, ty, repr: Repr::Int })
            .collect();
        Ty::Iter(Arc::new(Ty::Shape(self.intern_shape(fields))))
    }

    pub(super) fn tc_surface_call(
        &mut self,
        surface: &str,
        prop: &str,
        c: &'a CallExpression<'a>,
        span: Span,
    ) -> Ty {
        let Some(member) = crate::api::find(surface, prop) else {
            self.err(span, format!("`{surface}.{prop}` is not supported"));
            return Ty::Error;
        };
        if let Some(why) = member.lower.unbuilt(surface, prop) {
            self.err(span, why);
        }
        let sig = self.api_signature(member, &Ty::Void, span);
        let n = c.arguments.len();
        let ok = if member.is_variadic {
            n >= sig.min
        } else {
            n >= sig.min && n <= sig.params.len()
        };
        if !ok {
            let want = if member.is_variadic {
                format!("at least {}", sig.min)
            } else if sig.min == sig.params.len() {
                format!("{}", sig.min)
            } else {
                format!("{} to {}", sig.min, sig.params.len())
            };
            self.err(
                c.span,
                format!("`{surface}.{prop}` takes {want} argument(s)"),
            );
        }
        // A member whose result is a function of its
        // arguments says so, and is the thing that knows what
        // it accepts: the rule validates them, because the
        // declared parameters cannot say "an array of promises
        // of anything".
        if let Some(t) = self.ret_rule(member, c) {
            return t;
        }
        // A variadic member repeats its last parameter, which
        // is what lets one line describe any number of them.
        let tail_fn = self.tail_is_callback(c);
        // What a `hint` rule reads: the arguments before the one it hints,
        // a string written out as the literal it is.
        let mut before: Vec<Ty> = Vec::new();
        for (i, arg) in c.arguments.iter().enumerate() {
            // A spread stands for however many arguments it
            // holds, so only a variadic member can take one.
            // Its expression is still typed either way, or the
            // lambda inside it would never be recorded.
            if let Argument::SpreadElement(sp) = arg {
                let want = sig.params.last().cloned().unwrap_or(Ty::Num);
                self.tc_spread_arg(sp, member.is_variadic, &want);
                continue;
            }
            if let Some(e) = arg.as_expression() {
                // A member that declares no parameters at all takes whatever
                // it is given: `rest join()` is any number of segments and the
                // constraint is the helper's rather than the table's. A `_`
                // parameter says the same thing one argument at a time, which
                // is what `util.types.isDate` takes.
                let want = crate::api::param_at(&sig.params, n, i, tail_fn)
                    .or_else(|| sig.params.last())
                    .cloned();
                let written = |t: Ty| match e.without_parentheses() {
                    Expression::StringLiteral(l) => Ty::StrLit(l.value.to_string()),
                    _ => t,
                };
                let Some(want) = want.filter(|w| *w != Ty::Void && !Self::options_as_value(member, i, e)) else {
                    let t = self.tc_expr(e, None);
                    before.push(written(t));
                    continue;
                };
                // What the argument is typed against may say more than what
                // it is checked against: a member's `hint` is where a callback
                // learns of a receiver, which the table's `Fn(..)` cannot spell.
                let hint = member.params_from.and_then(|rule| rule(&before, &[], None).get(i).cloned()).unwrap_or_else(|| want.clone());
                let t = self.tc_expr(e, Some(&hint));
                before.push(written(t.clone()));
                // The same assignability the rest of the checker uses. This
                // was `is_num()` when only `Math` and `String` reached here,
                // which read "expected `string`, found `string`" the first
                // time a surface with a string parameter did.
                let want = if member.defaults_at(i) && !want.is_opt() { want.opt() } else { want };
                self.check_assign(e.span(), &t, &want);
            }
        }
        sig.ret
    }

    /// The result a member's rule computes, where it has one.
    ///
    /// Four call shapes reach the table -- a module function, a named import
    /// of one, a static, and a method -- and each used to run this dance
    /// itself. `dns.lookup` through `import * as dns` was the one that did
    /// not: that path read the declared result alone, which is the `_` a
    /// member with a rule writes, and `_` is `void`.
    pub(super) fn ret_rule(
        &mut self,
        m: &'static crate::api::Member,
        c: &'a CallExpression<'a>,
    ) -> Option<Ty> {
        self.ret_rule_on(m, c, &Ty::Void)
    }

    pub(super) fn api_query_type(&mut self, member: &'static crate::api::Member, span: Span) -> Ty {
        self.api_query_type_declared(member, None, span)
    }

    /// The same, with what the platform's own declaration of the function
    /// says where the table wrote `_`: `fetch`'s input is a union and its
    /// init a layout, neither of which a line of the table can spell, and a
    /// `typeof fetch` is the type a function written against it takes.
    pub(super) fn api_query_type_declared(
        &mut self,
        member: &'static crate::api::Member,
        named_at: Option<oxc_syntax::node::NodeId>,
        span: Span,
    ) -> Ty {
        let signature = self.api_signature(member, &Ty::Void, span);
        let mut params = signature.params;
        if params.contains(&Ty::Void)
            && let Some(node) = named_at
            && let Some(Ty::Fn(declared)) = self.checked_query(node, span)
        {
            for (param, says) in params.iter_mut().zip(&declared.params) {
                if *param == Ty::Void {
                    *param = says.clone();
                }
            }
        }
        let declared = signature.ret;
        let ret = if member.return_inferred && let Some(rule) = member.ret_from {
            // Type queries have no call expressions. Resolve the same return
            // rule from the declared parameter types, never its `_` placeholder.
            let mut context = RetCtx {
                inf: self, member: member.name, args: params.clone(), type_args: Vec::new(),
                names: Vec::new(), opts: Vec::new(), literals: Vec::new(), recv: Ty::Void,
                proves: Vec::new(), at: None, intl: None,
                query_reads: Some(std::cell::Cell::new(false)),
            };
            let answer = rule(&mut context);
            if context.query_reads.as_ref().is_some_and(std::cell::Cell::get) {
                self.err(span, format!("`typeof {}.{}` needs a declared result type: its return rule depends on call arguments, options, or receiver information", member.surface, member.name));
                return Ty::Error;
            }
            match answer {
                Ok(ty) => ty,
                Err(message) => {
                    self.err(span, format!("cannot resolve `typeof {}.{}`: {message}", member.surface, member.name));
                    return Ty::Error;
                }
            }
        } else if member.return_inferred {
            self.err(span, format!("`typeof {}.{}` needs a declared result type", member.surface, member.name));
            return Ty::Error;
        } else {
            declared
        };
        if member.is_property { return ret; }
        let min = if member.is_variadic && !member.is_rest { params.len() } else { member.min };
        for param in &mut params {
            if *param == Ty::Void { *param = Ty::Unknown; }
        }
        if member.is_rest {
            if params.len() != 1 {
                self.err(span, format!("`typeof {}.{}` needs a declared rest parameter type", member.surface, member.name));
                return Ty::Error;
            }
            params[0] = Ty::Array(Arc::new(params[0].clone()));
        }
        Ty::Fn(Arc::new(crate::ty::FnTy::with_rest(params, ret, min, member.is_rest)))
    }

    /// The same, for a method, whose rule may need what it was called on.
    /// `filter` is the one: what it answers is the receiver's own type unless
    /// the callback proves something narrower.
    /// Which `Intl` construction a call's receiver came from.
    ///
    /// A `new` expression is one and a `const` bound to one is one, which is
    /// the same pair a pattern is found through and for the same reason: the
    /// answer was decided where the options were written, so a member reached
    /// on the value has to reach back to that node.
    pub(super) fn intl_of_callee(&self, callee: &Expression<'a>) -> Option<u32> {
        let object = match callee {
            Expression::StaticMemberExpression(m) => &m.object,
            _ => return None,
        };
        if let Some(i) = self.a.intl_at.get(&object.node_id()) {
            return Some(*i);
        }
        let Expression::Identifier(id) = object.without_parentheses() else { return None };
        self.a.intl_of.get(&self.sym_of(id)?).copied()
    }

    /// The fields an object literal under an assertion wrote, each typed as
    /// its own value was.
    ///
    /// The literal's type is no use for this: under `as object` it is laid
    /// out as the record the assertion asked for, which names no field. What
    /// each property's value turned out to be is still on its node.
    fn asserted_fields(&self, e: &Expression<'a>) -> Option<Vec<Field>> {
        if matches!(e.without_parentheses(), Expression::ObjectExpression(_)) {
            return None;
        }
        written_object(e)?
            .properties
            .iter()
            .map(|p| {
                let ObjectPropertyKind::ObjectProperty(p) = p else { return None };
                Some(Field {
                    optional: false,
                    name: p.key.static_name()?.to_string(),
                    ty: self.ty_at_opt(p.value.node_id())?,
                    repr: crate::ty::Repr::F64,
                })
            })
            .collect()
    }

    pub(super) fn ret_rule_on(
        &mut self,
        m: &'static crate::api::Member,
        c: &'a CallExpression<'a>,
        recv: &Ty,
    ) -> Option<Ty> {
        let rule = m.ret_from?;
        // A callback is typed against what the member declares it takes, or a
        // lambda written at the call has nothing to infer its parameters from.
        //
        // Two limits on that. Only a callback: every other argument is typed
        // without a hint, which is what keeps a string literal narrow enough
        // for `written_name` to read the name out of it. And only where the
        // callback's declared *result* says something, because `_` there is
        // the table saying it has nothing true to write, and a rule reading
        // what the body answers would be handed the `void` the hint imposed:
        // `als.run(store, () => n)` is what that broke.
        let want = self.api_signature(m, recv, c.span).params;
        let hinted = |t: &Ty| match t {
            Ty::Fn(f) => f.ret != Ty::Void,
            _ => false,
        };
        // An empty array literal is the other argument that needs the hint,
        // and it is safe where a written-out one is not: there is no element
        // to widen, so nothing a rule reads off the argument can change.
        // `new Intl.ListFormat("en").formatToParts([])` is what wanted this.
        //
        // An object literal is the same case one level down: its fields have
        // no type but the one the parameter gives them, and an empty list
        // inside one is refused without it. `port.postMessage({ words: [] })`
        // is what wanted this, the parameter being the paired message type.
        let empty_list = |e: &Expression<'a>, t: &Ty| match e.without_parentheses() {
            Expression::ArrayExpression(a) => a.elements.is_empty() && matches!(t.inner(), Ty::Array(_)),
            Expression::ObjectExpression(_) => !matches!(t, Ty::Void | Ty::Any | Ty::Unknown),
            _ => false,
        };
        // A member whose callback follows an *argument* rather than the
        // receiver says so, and is handed what has been typed so far: the
        // array comes first, so by the time the callback is reached its
        // element type is known. `parMap` is the shape that wanted it.
        // `f.call(this, ...)` and `f.apply(this, args)` drop the receiver: a
        // function value here is a code pointer and an environment, with no
        // slot for one. So the `this` written there is the one place a
        // `function` expression's own `this` may be named, nothing being able
        // to observe which value it was. Every other reading of it stays
        // refused.
        let drops_this =
            matches!(m.name, "call" | "apply") && matches!(recv.inner(), Ty::Fn(_));
        if drops_this && m.name == "apply" {
            self.a.function_applies.insert(c.node_id());
        }
        let type_args: Vec<Ty> = match &c.type_arguments {
            Some(a) => a.params.iter().map(|t| self.resolve(t)).collect(),
            None => Vec::new(),
        };
        // A hint a rule computed from type arguments the call wrote is the
        // program's declaration of the argument, and types it whatever it is.
        let declared = |t: &Ty| {
            m.params_from.is_some() && !type_args.is_empty() && !matches!(t, Ty::Undef | Ty::Void)
        };
        // What the call is wanted as, which a rule may infer a type argument
        // from where none is written. A hint that came from it is a
        // declaration as one written would be; which do is what the rule
        // answers differently without it.
        let wanted = self.call_wanted.clone();
        let mut args: Vec<Ty> = Vec::new();
        // What a `hint` rule reads, a string written out being the literal it
        // is: `process.on("exit", (code) => ...)` hands its listener a status.
        let mut before: Vec<Ty> = Vec::new();
        for arg in &c.arguments {
            // A spread is typed for what it holds, which the builder reads,
            // and is not a position a rule reads by index.
            if let Argument::SpreadElement(sp) = arg {
                let t = self.tc_expr(&sp.argument, None);
                if !matches!(t.inner(), Ty::Tuple(_)) {
                    self.spread_arg(sp, &t);
                }
                continue;
            }
            let Some(e) = arg.as_expression() else { continue };
            let (shape, inferred) = match m.params_from {
                Some(rule) => {
                    let shape = rule(&before, &type_args, wanted.as_ref());
                    let plain = rule(&before, &type_args, None);
                    let inferred = shape.get(args.len()).is_some() && shape.get(args.len()) != plain.get(args.len());
                    (shape, inferred)
                }
                None => (want.clone(), false),
            };
            let hint = shape
                .get(args.len())
                .filter(|t| hinted(t) || empty_list(e, t) || declared(t) || inferred)
                .cloned();
            // A record the rule names, which is a layout only once this
            // program's shapes are in hand.
            let hint = hint.map(|h| self.table_records(&h).unwrap_or(h));
            // `f.apply(x, [])`: the list is what the function is called with,
            // so an empty one is an empty list of what it takes.
            let hint = match (drops_this && m.name == "apply" && args.len() == 1, recv.inner(), e) {
                (true, Ty::Fn(f), Expression::ArrayExpression(a)) if a.elements.is_empty() => {
                    Some(Ty::Array(Arc::new(f.params.first().cloned().unwrap_or(Ty::Unknown))))
                }
                _ => hint,
            };
            let prev =
                std::mem::replace(&mut self.this_dropped, drops_this && args.is_empty());
            let tuple = m.tuple_args.contains(&args.len()).then_some(e.node_id());
            let previous_tuple = std::mem::replace(&mut self.tuple_context, tuple);
            let t = self.tc_expr(e, hint.as_ref());
            self.tuple_context = previous_tuple;
            self.this_dropped = prev;
            before.push(match e.without_parentheses() {
                Expression::StringLiteral(l) => Ty::StrLit(l.value.to_string()),
                _ => t.clone(),
            });
            args.push(t);
        }
        let names: Vec<Option<String>> = c
            .arguments
            .iter()
            .filter_map(|a| a.as_expression())
            .enumerate()
            .map(|(i, e)| {
                if let Some(name) = written_name(settled(self.sem(), e)) {
                    return Some(name);
                }
                if let Some(Ty::StrLit(s)) = args.get(i).map(Ty::inner) {
                    self.set_index_key(e.node_id(), s.clone());
                    return Some(s.clone());
                }
                None
            })
            .collect();
        let opts: Vec<Vec<(String, String)>> = c
            .arguments
            .iter()
            .filter_map(|a| a.as_expression())
            .map(|e| written_opts(settled(self.sem(), e)))
            .collect();
        let literals: Vec<Option<Vec<Field>>> = c
            .arguments
            .iter()
            .filter_map(|a| a.as_expression())
            .map(|e| self.asserted_fields(e))
            .collect();
        let proves: Vec<Option<Ty>> = c
            .arguments
            .iter()
            .filter_map(|a| a.as_expression())
            .map(|e| {
                let expr = e.without_parentheses();
                self.a
                    .fn_value
                    .get(&(self.scope, expr.node_id()))
                    .and_then(|key| self.a.fns.get(key))
                    .and_then(|sig| sig.predicate.clone())
                    .or_else(|| self.callee_predicate(e))
                    .filter(|p| !p.asserts && !p.bare && p.param == 0)
                    .map(|p| p.ty)
            })
            .collect();
        let at = Some((self.file, c.span));
        let intl = self.intl_of_callee(&c.callee);
        // A call answering an empty record nothing has decided the values of
        // yet, or an empty literal, as the first argument: a member answering
        // its target makes that record the one it answers, so it is made at
        // that type.
        let undecided = match (args.first(), c.arguments.first().and_then(|a| a.as_expression())) {
            (Some(Ty::Dict(v)), Some(e @ Expression::CallExpression(_))) if **v == Ty::Never => Some(e.node_id()),
            (Some(Ty::Shape(_)), Some(e @ Expression::ObjectExpression(o))) if o.properties.is_empty() => Some(e.node_id()),
            _ => None,
        };
        if m.surface == "Object"
            && m.name == "assign"
            && let Some(Ty::Class(cname)) = args.first().map(Ty::inner)
            && args[1..].iter().any(|s| matches!(s.inner(), Ty::Dict(_) | Ty::Indexed { .. }))
        {
            if let Some(ci) = self.a.classes.get_mut(cname) {
                ci.open = true;
            }
            for s in &args[1..] {
                match s.inner() {
                    Ty::Dict(v) => {
                        let _ = self.compatible(v, &Ty::Unknown);
                    }
                    Ty::Indexed { value, .. } => {
                        let _ = self.compatible(value, &Ty::Unknown);
                    }
                    _ => {}
                }
            }
        }
        let assign_target = (m.surface == "Object" && m.name == "assign")
            .then(|| match args.first().map(Ty::inner) {
                Some(Ty::Shape(ti)) => Some((*ti, false)),
                Some(Ty::Iface(ti)) => Some((*ti, true)),
                _ => None,
            })
            .flatten();
        let answer = {
            let mut cx =
                RetCtx { inf: self, member: m.name, args, type_args, names, opts, literals, recv: recv.clone(), proves, at, intl, query_reads: None };
            rule(&mut cx)
        };
        let first_is_literal = c
            .arguments
            .first()
            .and_then(|a| a.as_expression())
            .is_some_and(|e| matches!(e.without_parentheses(), Expression::ObjectExpression(_)));
        if !self.speculative
            && !first_is_literal
            && let Some((ti, was_iface)) = assign_target
            && let Ok(Ty::Shape(merged) | Ty::Iface(merged)) = &answer
            && *merged != ti
        {
            self.assign_merged.push((ti, *merged, was_iface));
            if was_iface {
                self.viewed.borrow_mut().insert(*merged);
            }
        }
        if let (Some(node), Ok(t @ Ty::Dict(v))) = (undecided, &answer)
            && **v != Ty::Never
        {
            self.set_ty(node, t.clone());
        }
        Some(match answer {
            Ok(t) => t,
            Err(msg) => {
                self.err(c.span, msg);
                Ty::Error
            }
        })
    }

    /// `p.then(f, g)` and `p.catch(g)`: the callbacks typed against what the
    /// promise settles with and what a rejection hands over, and the chained
    /// promise settling with what the check stage says, `Promise<T | R>` as
    /// `tsc` forms it. A handler that only throws adds nothing to it, and one
    /// answering a promise adds what that settles with. Each callback's
    /// return is typed against that value without being held to it, so
    /// `readdir(d).catch(() => [])` is an array of entries.
    fn promise_reaction_ty(&mut self, c: &'a CallExpression<'a>, m: &'a StaticMemberExpression<'a>, prop: &str, value: &Ty, hint: Option<&Ty>) -> Ty {
        // A call in an optional chain is typed as the chain is, absent where
        // the chain stopped; what it settles with is the promise's either way.
        let checked = self.checked_type(c.node_id()).or_else(|| self.checked_chain_type(c.node_id()));
        // The receiver read as `any` there and as a promise here: what the
        // paths answer decides it, below.
        let settled = match checked.map(|t| if self.checked_is_any(t) { Ok(Ty::Promise(Arc::new(Ty::Any))) } else { self.lower(c.span, t) }) {
            Some(Ok(t)) => match t.inner() {
                Ty::Promise(v) => Ok((**v).clone()),
                other => Err(format!("it is a `{}`", self.a.show(other))),
            },
            Some(Err(why)) => Err(why),
            None => Err("the check stage has no type for it".to_string()),
        };
        // A chain `tsc` settles with `any`, read where a promise of one type
        // is wanted: `text().then((t) => JSON.parse(t))` returned as a
        // `Promise<T>`. The callbacks answer that type, so what they make is
        // made as it, a parse decoding to it rather than to a value read
        // back out of an `unknown`.
        let settled = match (settled, hint.map(Ty::inner)) {
            (Ok(Ty::Any), Some(Ty::Promise(want))) if !matches!(**want, Ty::Any | Ty::Unknown) => Ok((**want).clone()),
            (settled, _) => settled,
        };
        let context = settled.clone().map_or(Ty::Never, |v| Ty::Awaitable(Arc::new(v)));
        let mut answers: Vec<(Span, Ty, Option<&'a Expression<'a>>)> = Vec::new();
        let (fulfilled, rejected) = match prop {
            "then" => (c.arguments.first().and_then(|a| a.as_expression()), c.arguments.get(1).and_then(|a| a.as_expression())),
            _ => (None, c.arguments.first().and_then(|a| a.as_expression())),
        };
        // `then(undefined, g)` passes the value through untouched, which is
        // `catch(g)`.
        let passes = prop == "then" && rejected.is_some() && fulfilled.is_some_and(crate::infer::absent_callback);
        if prop == "then" && !passes {
            if c.arguments.len() > 2 {
                self.err(m.span, "`then` takes two callbacks at most");
            }
            let Some(e) = fulfilled else {
                self.err(m.span, "`then` takes a callback");
                return Ty::Error;
            };
            // A promise that settles with nothing hands its callback `undefined`
            // if the callback declares a parameter, and nothing otherwise:
            // a `void` parameter is not a value LLVM has, so `Ty::Undef` stands
            // in for it.
            let settled = if *value == Ty::Void { Ty::Undef } else { value.clone() };
            let params = vec![settled.clone()];
            let cb = Ty::Fn(Arc::new(crate::ty::FnTy::new(params, context.clone())));
            let got = self.tc_expr(e, Some(&cb));
            let Ty::Fn(f) = got.inner() else {
                self.err(e.span(), format!("`then` takes a function, found `{}`", self.a.show(&got)));
                return Ty::Error;
            };
            if f.params.len() > 1 {
                self.err(e.span(), "`then`'s callback takes one argument");
            }
            // Narrower than what the promise settles with is the callback's
            // own reading of a promise `tsc` types as `any`: it is handed the
            // value through the adapter, which tests it as an assertion does.
            let receiver_any = self.checked_settles_any(m.object.node_id());
            if let Some(want) = f.params.first()
                && !self.compatible(&settled, want)
                && !(receiver_any && self.type_relation().asserted(&settled, want).is_some())
            {
                self.err(e.span(), format!("`then`'s callback takes `{}`, but the promise settles with `{value}`", self.a.show(want)));
            }
            answers.push((e.span(), f.ret.clone(), Some(e)));
        } else {
            answers.push((m.span, value.clone(), None));
        }
        if let Some(e) = rejected {
            let reason = self.catch_reason(e);
            let cb = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![reason], context)));
            // The reaction reads the reason out of an `unknown`, whatever the
            // handler reads it as.
            self.throwable(&Ty::Class("Error".into()));
            let got = self.tc_expr(e, Some(&cb));
            let Ty::Fn(f) = got.inner() else {
                self.err(e.span(), format!("`{prop}` takes a function, found `{}`", self.a.show(&got)));
                return Ty::Error;
            };
            if f.params.len() > 1 {
                self.err(e.span(), format!("`{prop}`'s handler takes one argument"));
            }
            answers.push((e.span(), f.ret.clone(), Some(e)));
        } else if prop == "catch" {
            self.err(m.span, "`catch` takes a handler");
            return Ty::Error;
        }
        let settled = match settled {
            Ok(settled) => settled,
            Err(why) => {
                self.err(c.span, format!("what this `{prop}` settles with has no representation here: {why}"));
                return Ty::Error;
            }
        };
        let answers: Vec<(Span, Ty)> = answers
            .into_iter()
            .map(|(span, answer, handler)| {
                let answer = match answer {
                    Ty::Promise(r) | Ty::Awaitable(r) => Arc::unwrap_or_clone(r),
                    t if t.inner() == &Ty::Void && settled == Ty::Void => Ty::Void,
                    t if t.inner() == &Ty::Void && settled != Ty::Void => Ty::Undef,
                    // A handler answering a value on one path and a promise
                    // of one on another, `(v) => (ok ? v : again())`: the
                    // chained promise settles with the one or adopts the
                    // other, so the handler written here answers a promise
                    // either way and its body makes one of the value.
                    sum @ Ty::Sum(_) => match self.adopting_handler(handler, &sum, &settled) {
                        Some(()) => settled.clone(),
                        None => sum,
                    },
                    other => other,
                };
                (span, answer)
            })
            .collect();
        // `any` is the check stage knowing nothing, a rejection reason read
        // as one leaking into what a handler answers; where every path
        // answers one type, that is what the promise settles with.
        let settled = match (&settled, answers.iter().filter(|(_, a)| *a != Ty::Never).map(|(_, a)| a).collect::<Vec<_>>().as_slice()) {
            (Ty::Any, [first, rest @ ..]) if rest.iter().all(|a| a == first) => (*first).clone(),
            _ => settled,
        };
        // Each path is converted into the value the chained promise settles
        // with by the reaction, so each has to be one of it: a callback
        // answering nothing answers `undefined`.
        for (span, answer) in answers {
            if answer != Ty::Never && !self.compatible(&answer, &settled) {
                self.err(span, format!("this answers `{}`, but the promise `{prop}` makes settles with `{}`", self.a.show(&answer), self.a.show(&settled)));
            }
        }
        Ty::Promise(Arc::new(settled))
    }

    /// A handler written at a `then` whose paths answer `settled` or a
    /// promise of it, made to answer the promise on every path.
    fn adopting_handler(&mut self, handler: Option<&'a Expression<'a>>, answer: &Ty, settled: &Ty) -> Option<()> {
        let members = self.a.tagged_members(answer)?;
        if !members.iter().any(|m| matches!(m, Ty::Promise(_))) {
            return None;
        }
        let fits = members.iter().all(|m| match m {
            Ty::Promise(held) => self.compatible(held, settled),
            other => self.compatible(other, settled),
        });
        if !fits {
            return None;
        }
        let node = match handler?.without_parentheses() {
            Expression::ArrowFunctionExpression(a) => a.node_id(),
            Expression::FunctionExpression(f) => f.node_id(),
            _ => return None,
        };
        let lam = self.lam_mut(node)?;
        if lam.is_async || lam.is_generator {
            return None;
        }
        lam.ret = Ty::Promise(Arc::new(settled.clone()));
        lam.ret_repr = Repr::F64;
        Some(())
    }

    /// A record as a type a program can write the name of.
    ///
    /// Through the same `record::ty` every rule goes through, so the name and
    /// the call that answers one reach a single interned shape rather than two
    /// layouts that render the same.
    /// What a `catch` handler reads its reason as. A promise rejects with
    /// whatever it was given, and `tsc` types the parameter `any`: a handler
    /// that annotates it gets that, one that reads the reason only as a value
    /// gets `unknown`, which holds a reason of any kind, and one that reads a
    /// member off it gets the `Error` it has to be for that to mean anything.
    fn catch_reason(&mut self, handler: &'a Expression<'a>) -> Ty {
        let params = match handler.without_parentheses() {
            Expression::ArrowFunctionExpression(f) => &f.params,
            Expression::FunctionExpression(f) => &f.params,
            _ => return Ty::Class("Error".into()),
        };
        let Some(first) = params.items.first() else { return Ty::Unknown };
        if let Some(a) = &first.type_annotation {
            return self.resolve(&a.type_annotation);
        }
        let quiet = std::mem::replace(&mut self.quiet, true);
        let before = self.quiet_errors;
        let probe = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Never)));
        let probing = std::mem::replace(&mut self.reason_probe, true);
        self.tc_expr(handler, Some(&probe));
        self.reason_probe = probing;
        let clean = self.quiet_errors == before;
        self.quiet_errors = before;
        self.quiet = quiet;
        if clean { Ty::Unknown } else { Ty::Class("Error".into()) }
    }

    /// A table type with every record it names laid out, the way a call to
    /// the member interns them.
    pub(super) fn table_records(&mut self, t: &Ty) -> Result<Ty, String> {
        let mut cx = RetCtx {
            inf: self, member: "", args: Vec::new(), type_args: Vec::new(), names: Vec::new(),
            opts: Vec::new(), literals: Vec::new(), recv: Ty::Void, proves: Vec::new(), at: None,
            intl: None, query_reads: None,
        };
        let resolved = crate::api::record::resolve(&mut cx, t)?;
        Ok(cx.inf.a.viewed_ty(&resolved))
    }

    pub(super) fn record_ty(&mut self, name: &str) -> Option<Ty> {
        let mut cx = RetCtx {
            inf: self,
            member: "",
            args: Vec::new(),
            type_args: Vec::new(),
            names: Vec::new(),
            opts: Vec::new(),
            literals: Vec::new(),
            recv: Ty::Void,
            proves: Vec::new(),
            at: None,
            intl: None,
            query_reads: None,
        };
        crate::api::record::ty(&mut cx, name).ok()
    }

    pub(super) fn api_signature(&mut self, member: &crate::api::Member, recv: &Ty, span: Span) -> crate::api::Sig {
        let mut signature = member.sig(recv);
        let mut context = RetCtx {
            inf: self, member: member.name, args: Vec::new(), type_args: Vec::new(), names: Vec::new(),
            opts: Vec::new(), literals: Vec::new(), recv: recv.clone(), proves: Vec::new(), at: None,
            intl: None, query_reads: None,
        };
        for ty in signature.params.iter_mut().chain(std::iter::once(&mut signature.ret)) {
            match crate::api::record::resolve(&mut context, ty) {
                Ok(resolved) => *ty = context.inf.a.viewed_ty(&resolved),
                Err(message) => { context.inf.err(span, message); *ty = Ty::Error; }
            }
        }
        signature
    }

    /// A table member read as a value, which is a function over its
    /// parameters: the layouts its signature names are interned here as a
    /// call to it interns them, so the value and the call agree on one.
    pub(super) fn api_value_type(&mut self, member: &'static crate::api::Member, span: Span) -> Option<Ty> {
        let declared = member.value_type()?;
        let mut context = RetCtx {
            inf: self, member: member.name, args: Vec::new(), type_args: Vec::new(), names: Vec::new(),
            opts: Vec::new(), literals: Vec::new(), recv: Ty::Void, proves: Vec::new(), at: None,
            intl: None, query_reads: None,
        };
        let resolved = match crate::api::record::resolve(&mut context, &declared) {
            Ok(resolved) => context.inf.a.viewed_ty(&resolved),
            Err(message) => {
                context.inf.err(span, message);
                return Some(Ty::Error);
            }
        };
        // A lowering written against arguments answers what its rule says of
        // the parameters the value has, which `api::typed` reads back for
        // the builder.
        let (Ty::Fn(mut signature), crate::api::Lower::Args(_)) = (resolved.clone(), member.lower) else {
            return Some(resolved);
        };
        match crate::api::typed::answer(&self.a, member, &signature.params) {
            Ok(ret) => Arc::make_mut(&mut signature).ret = ret,
            Err(message) => {
                self.err(span, message);
                return Some(Ty::Error);
            }
        }
        Some(Ty::Fn(signature))
    }

    pub(super) fn api_callable(&mut self, surface: &str, name: &str, span: Span) -> Option<crate::api::Sig> {
        let member = crate::api::find(surface, name)?;
        (!member.is_property).then(|| self.api_signature(member, &Ty::Void, span))
    }

    /// The same for a property, which has no call to read arguments from.
    ///
    /// `MessageEvent.data` is the one: its result is a union, and a union is
    /// interned per program, so the table can no more write it than it can
    /// write a shape. Without this the declared `_` was the answer, and `_` is
    /// `void`.
    pub(super) fn prop_rule(&mut self, m: &'static crate::api::Member, recv: &Ty) -> Option<Ty> {
        let rule = m.ret_from?;
        let answer = {
            let mut cx = RetCtx {
                inf: self,
                member: m.name,
                args: Vec::new(),
                type_args: Vec::new(),
                names: Vec::new(),
                opts: Vec::new(),
                literals: Vec::new(),
                recv: recv.clone(),
                proves: Vec::new(),
                at: None,
                intl: None,
                query_reads: None,
            };
            rule(&mut cx)
        };
        Some(answer.unwrap_or(Ty::Num))
    }

    pub(super) fn api_property_ty(&mut self, surface: &str, prop: &str) -> Option<Ty> {
        let m = crate::api::find(surface, prop)?;
        if !m.is_property {
            return None;
        }
        Some(self.prop_rule(m, &Ty::Void).unwrap_or_else(|| (m.ret)(&Ty::Void)))
    }

    /// `hint` is what the position the call sits in expects, where it says
    /// anything. Only one member reads it: `Array.from({ length: n })` has
    /// nothing in its argument to say what the array holds, and TypeScript
    /// resolves the same call from the same place.
    /// `c.m.bind(c)`, which is the receiver-carrying way to name a method.
    ///
    /// JavaScript's `c.m` is the method with no receiver at all, so calling it
    /// reads `this` as `undefined` and throws; `bind` is what puts the two
    /// together, and what this answers is the function that comes out. The
    /// argument has to be the receiver itself, because a closure over one
    /// object cannot be the method of another whose layout is different.
    fn tc_bind(&mut self, c: &'a CallExpression<'a>) -> Option<Ty> {
        let Expression::StaticMemberExpression(outer) = &c.callee else { return None };
        if outer.property.name != "bind" {
            return None;
        }
        let Expression::StaticMemberExpression(inner) = &outer.object else { return None };
        // Quietly first, because a receiver that is not a class is not this
        // form at all and the ordinary path types it again and reports what is
        // wrong with it. Once it is one, the same expression is typed for real
        // so a mistake inside it is still reported.
        let quiet = std::mem::replace(&mut self.quiet, true);
        let probe = self.tc_expr(&inner.object, None);
        self.quiet = quiet;
        let Ty::Class(cls) = probe.inner().clone() else { return None };
        let name = inner.property.name.as_str().to_string();
        let sig = self.a.classes.get(&cls)?.methods.get(&name)?.clone();
        // Arguments after the receiver are the general `bind`'s, over the
        // method read as a value.
        let one = c.arguments.first().and_then(|a| a.as_expression());
        let one = one.filter(|_| c.arguments.len() == 1)?;
        let recv = self.tc_expr(&inner.object, None);
        let got = self.tc_expr(one, Some(&recv));
        if !self.compatible(&got, &recv) {
            self.err(
                one.span(),
                format!(
                    "`{cls}.{name}.bind` binds a `{cls}` or something that derives from \
                     one, and this is a {}",
                    self.a.show(&got)
                ),
            );
        }
        Some(Ty::Fn(Arc::new(sig.as_value())))
    }

    /// A call through a member, `o.m(...)`: `m` is the member, which is the
    /// callee as written or the one under a `!` or an `as` around it.
    /// The members a union value may be, one entry for each.
    pub(super) fn union_members_of(&self, t: &Ty) -> Option<Vec<Ty>> {
        match t.inner() {
            Ty::Sum(_) => self.a.tagged_members(t.inner()),
            Ty::Union(u) => {
                let mut out: Vec<Ty> = Vec::new();
                for (_, _, owner) in self.a.union_arms(*u) {
                    let m = self.a.member_ty(&owner);
                    if !out.contains(&m) {
                        out.push(m);
                    }
                }
                Some(out)
            }
            _ => None,
        }
    }

    /// Class methods and callable fields reachable through every member of an
    /// object union (`Ty::Union` or `Ty::Sum`), including mixed `Class | Shape`
    /// and `Class | Iface` unions.
    fn union_callables(&mut self, ty: &Ty, name: &str) -> Option<Vec<(Ty, UnionCallable)>> {
        let members: Vec<Ty> = match ty.inner() {
            Ty::Sum(i) => self.a.sums.get(*i as usize)?.members.clone(),
            Ty::Union(i) => {
                let info = self.a.unions.get(*i as usize)?;
                if info.tag == name {
                    return None;
                }
                info.members.iter().map(|(_, o)| self.a.member_ty(o)).collect()
            }
            _ => return None,
        };
        if members.is_empty() {
            return None;
        }
        let mut out = Vec::with_capacity(members.len());
        for member in members {
            let entry = match member.inner().clone() {
                Ty::Class(class) => {
                    if !self.a.class_member_visible(&class, name) {
                        return None;
                    }
                    let field_ty = self
                        .a
                        .classes
                        .get(&class)
                        .and_then(|ci| ci.field(name).map(|(_, f)| f.ty.clone()))
                        .map(|t| self.inferred_field_type(t));
                    if let Some(t) = field_ty
                        && let Ty::Fn(ft) = t.inner()
                    {
                        UnionCallable::Field(Arc::clone(ft), t.is_opt())
                    } else if let Some(sig) =
                        self.a.classes.get(&class).and_then(|ci| ci.methods.get(name)).cloned()
                    {
                        UnionCallable::Method(class, Box::new(sig))
                    } else if let Some((_, f)) = self.a.proto_slot(&class, name) {
                        let t = self.inferred_field_type(f.ty);
                        let Ty::Fn(ft) = t.inner() else { return None };
                        UnionCallable::Field(Arc::clone(ft), t.is_opt())
                    } else {
                        return None;
                    }
                }
                Ty::Shape(i) | Ty::Iface(i) => {
                    let f = self.a.shapes.get(i as usize)?.field(name)?.1.ty.clone();
                    let t = self.inferred_field_type(f);
                    let Ty::Fn(ft) = t.inner() else { return None };
                    UnionCallable::Field(Arc::clone(ft), t.is_opt())
                }
                Ty::Fn(sig) => {
                    let props = sig.properties?;
                    let f = self.a.shapes.get(props as usize)?.field(name)?.1.ty.clone();
                    let t = self.inferred_field_type(f);
                    let Ty::Fn(ft) = t.inner() else { return None };
                    UnionCallable::Field(Arc::clone(ft), t.is_opt())
                }
                _ => return None,
            };
            out.push((member, entry));
        }
        Some(out)
    }

    /// The element a union of arrays is read at by a method that calls back
    /// per element: the union of its members' elements. A tabled method's
    /// callback is typed against the array as the table spells it, so one
    /// that takes the array as well is refused rather than handed a copy.
    fn array_union_elem(&mut self, recv: &Ty, prop: &str, c: &'a CallExpression<'a>) -> Option<Ty> {
        const UNTABLED: &[&str] = &["map", "flatMap", "reduce", "reduceRight", "find", "findLast"];
        const TABLED: &[&str] = &["forEach", "filter", "some", "every", "findIndex", "findLastIndex"];
        if !UNTABLED.contains(&prop) && !TABLED.contains(&prop) {
            return None;
        }
        let members = self.union_members_of(recv)?;
        let elems: Vec<Ty> = members.iter()
            .map(|m| match m {
                Ty::Array(e) => Some((**e).clone()),
                Ty::ArrayMin(arr, _) => match arr.inner() {
                    Ty::Array(e) => Some((**e).clone()),
                    _ => None,
                },
                Ty::OpenTuple(o) => match o.array.inner() {
                    Ty::Array(e) => Some((**e).clone()),
                    _ => None,
                },
                _ => None,
            })
            .collect::<Option<_>>()?;
        if elems.len() < 2 {
            return None;
        }
        if TABLED.contains(&prop) {
            let at = 2;
            let takes = c.arguments.first().and_then(|a| a.as_expression()).is_some_and(|e| match e.without_parentheses() {
                Expression::ArrowFunctionExpression(f) => f.params.items.len() > at || f.params.rest.is_some(),
                Expression::FunctionExpression(f) => f.params.items.len() > at || f.params.rest.is_some(),
                _ => false,
            });
            if takes {
                self.err(
                    c.span,
                    format!("`{prop}` on a union of arrays hands its callback the array, which is one of several types here; read it from the outer binding instead"),
                );
                return None;
            }
        }
        let mut parts = UnionParts::default();
        for e in &elems {
            self.collect_member(e.clone(), &mut parts);
        }
        let elem = self.assemble_union(c.span, parts);
        for e in &elems {
            self.compatible(e, &elem);
        }
        Some(elem)
    }

    /// A call of a table member on a receiver of type `recv`.
    fn tc_table_method(&mut self, c: &'a CallExpression<'a>, member: &'static crate::api::Member, recv: &Ty, prop: &str) -> Ty {
        let recv = recv.clone();
        let prop = prop.to_string();
        let sg = self.api_signature(member, &recv, c.span);
        // A member with a `from` rule declares `_`, which is `void`:
        // what it answers is what the rule computes. The static half
        // and the module half both consult this and the method half
        // did not, so `socket.address()` typed as `void`.
        if let Some(t) = self.ret_rule_on(member, c, &recv) {
            return t;
        }
        let n = c.arguments.len();
        if n < sg.min || (!sg.variadic && n > sg.params.len()) {
            self.err(
                c.span,
                format!("`{prop}` takes {}..{} argument(s), got {n}", sg.min, sg.params.len()),
            );
        }
        // `f.call(this, ...)` and `f.apply(this, args)` drop the
        // receiver: a function value here is a code pointer and an
        // environment, with no slot for one. So the `this` written
        // there is the one place a `function` expression's own `this`
        // may be named, nothing being able to observe which value it
        // was. Every other reading of it there stays refused.
        let drops_this = matches!(prop.as_str(), "call" | "apply")
            && matches!(recv.inner(), Ty::Fn(_));
        if drops_this && prop == "apply" {
            self.a.function_applies.insert(c.node_id());
        }
        for (i, arg) in c.arguments.iter().enumerate() {
            // A spread stands for however many arguments it holds, so only
            // a variadic member can take one, and what it holds has to be
            // what the repeated last parameter is.
            if let Argument::SpreadElement(sp) = arg {
                let want = sg.params.last().cloned().unwrap_or(Ty::Unknown);
                self.tc_spread_arg(sp, sg.variadic, &want);
                continue;
            }
            let Some(e) = arg.as_expression() else { continue };
            let prev = std::mem::replace(&mut self.this_dropped, drops_this && i == 0);
            match sg.params.get(i) {
                // A `_` parameter is the table saying it has nothing
                // true to write in that position, which is what a
                // member whose lowering reads the argument's own type
                // declares: `res.end` takes a string or bytes and
                // `writeHead` a reason or an object. The other two
                // paths already read it this way.
                Some(want) if *want == Ty::Void => {
                    self.tc_expr(e, None);
                }
                Some(want) => {
                    let got = self.tc_expr(e, Some(want));
                    let want = if member.defaults_at(i) && !want.is_opt() { want.clone().opt() } else { want.clone() };
                    self.check_assign(e.span(), &got, &want);
                }
                // Past the declared parameters, which is where a
                // variadic member's arguments live. They still have to
                // be typed: `build.rs` reads the type of each to decide
                // how to write it, and one nobody typed is a literal
                // with no layout. The last declared parameter is what
                // they are, which is what makes `push` over a set of
                // string literals accept one.
                None => {
                    let want = sg.params.last().cloned();
                    let got = self.tc_expr(e, want.as_ref());
                    if let Some(w) = &want {
                        self.check_assign(e.span(), &got, w);
                    }
                }
            }
            self.this_dropped = prev;
        }
        sg.ret
    }

    /// The classes that can stand behind a value of `held` and have a
    /// method `member`, each the top of its own hierarchy: a class is itself
    /// and what derives from it, and a view is every class with its members.
    fn classes_behind(&self, held: &Ty, member: &str) -> Vec<String> {
        let has = |class: &String| self.a.classes.get(class).is_some_and(|info| info.methods.contains_key(member));
        let relation = self.type_relation();
        let scratch = std::cell::RefCell::default();
        let relation = crate::relation::TypeRelation { viewed: &scratch, ..relation };
        let behind: Vec<String> = match held.inner() {
            Ty::Class(base) => self
                .a
                .class_order
                .iter()
                .filter(|class| Self::derives_from(&self.a, class, base) && has(class))
                .cloned()
                .collect(),
            Ty::Shape(view) | Ty::Iface(view) => self
                .a
                .class_order
                .iter()
                .filter(|class| has(class) && relation.satisfies_view(&Ty::Class((*class).clone()), *view))
                .cloned()
                .collect(),
            _ => Vec::new(),
        };
        let roots: Vec<String> = behind
            .iter()
            .filter(|class| !behind.iter().any(|other| other != *class && Self::derives_from(&self.a, class, other)))
            .cloned()
            .collect();
        // When multiple matching classes derive from one common ancestor class
        // that declares `member` (abstract or concrete, e.g. an abstract base
        // whose concrete subclasses satisfy `view`), dispatch through that base.
        if roots.len() > 1 {
            let mut cur = self.a.classes.get(&roots[0]).and_then(|ci| ci.base.as_deref());
            while let Some(base) = cur {
                let base_name = base.to_string();
                if has(&base_name) && roots.iter().all(|c| Self::derives_from(&self.a, c, base)) {
                    return vec![base_name];
                }
                cur = self.a.classes.get(base).and_then(|ci| ci.base.as_deref());
            }
        }
        roots
    }

    /// `(x as any).m(...)`: the receiver read as the class that has `m`.
    ///
    /// The assertion forgets what `x` is for `tsc` and changes nothing
    /// about the value, and the program is closed: the classes a value of
    /// `x`'s type can be are all in hand, so the member is found among them
    /// while compiling. The assertion is then the downcast to that class,
    /// checked where it is written as every downcast is.
    fn any_receiver(&mut self, object: &'a Expression<'a>, member: &str) -> Option<Ty> {
        let Expression::TSAsExpression(asserted) = crate::loader::see_parens(object) else { return None };
        if !matches!(asserted.type_annotation, TSType::TSAnyKeyword(_)) {
            return None;
        }
        let held = self.tc_expr(&asserted.expression, None);
        let classes = self.classes_behind(&held, member);
        let [class] = classes.as_slice() else {
            if classes.len() > 1 {
                if self.compatible(&held, &Ty::Unknown) {
                    return None;
                }
                self.err(
                    asserted.span,
                    format!(
                        "`{member}` is a method of {} here, and a call through `any` has one class to                          reach: assert the one meant",
                        classes.iter().map(|class| format!("`{class}`")).collect::<Vec<_>>().join(" and ")
                    ),
                );
                return Some(Ty::Error);
            }
            return None;
        };
        let class = Ty::Class(class.clone());
        // Asked as the assertion to that class would be, which is also what
        // records the reading for the builder to make. For a common base class
        // whose concrete subclasses satisfy `held`'s view, erase the view to
        // `unknown` and assert to `class`.
        if self.type_relation().asserted(&held, &class).is_none()
            && !(matches!(held.inner(), Ty::Iface(_) | Ty::Shape(_))
                && self.compatible(&held, &Ty::Unknown)
                && self.type_relation().asserted(&Ty::Unknown, &class).is_some())
        {
            return None;
        }
        let Ty::Class(name) = &class else { unreachable!("made a class above") };
        self.any_receivers.push((self.file, asserted.span, held, member.to_string(), name.clone()));
        self.set_ty(asserted.node_id(), class.clone());
        self.set_ty(object.node_id(), class.clone());
        Some(class)
    }

    /// The same question once every generic instance has been made: a class
    /// instantiated after the call was read may have the member too, and the
    /// call was compiled for one.
    pub(super) fn settle_any_receivers(&mut self) {
        for (file, span, held, member, answered) in std::mem::take(&mut self.any_receivers) {
            let classes = self.classes_behind(&held, &member);
            if classes.as_slice() != [answered.clone()] {
                self.file = file;
                self.err(
                    span,
                    format!(
                        "`{member}` was read as `{answered}`'s here, and {} has it as well by the end of the                          program: assert the one meant",
                        classes
                            .iter()
                            .filter(|class| **class != answered)
                            .map(|class| format!("`{class}`"))
                            .collect::<Vec<_>>()
                            .join(" and ")
                    ),
                );
            }
        }
    }

    /// A call to a class's static method, the class written by name or
    /// arriving as a value, or nothing where it has no method of the name.
    fn tc_static_call(
        &mut self,
        cls: &str,
        prop: &str,
        c: &'a CallExpression<'a>,
        hint: Option<&Ty>,
    ) -> Option<Ty> {
        // A generic static has no signature until this call says what
        // its parameters are, which is the ordinary generic path.
        let gkey = format!("{cls}.static.{prop}");
        if let Some(g) = self.generic_statics.get(&gkey).cloned() {
            // One body per set of type arguments, compiled as a function of
            // its own: it has no receiver to reach an evaluation's captures
            // and statics through, which a class written in a function
            // keeps on the constructor that evaluation made.
            if self.a.statics_on_value(cls) {
                self.err(
                    c.span,
                    format!(
                        "`{prop}` is a static method with type parameters of its own on a class \
                         written in a function, which is not built: each evaluation of such a \
                         class keeps its own statics and captures, and a generic static has no \
                         receiver to reach them through"
                    ),
                );
                return Some(Ty::Error);
            }
            return Some(self.tc_generic_call(c, &g, hint));
        }
        let sg = self.a.static_method(cls, prop)?;
        if self.probing {
            let fkey = self.a.static_body_key(cls, prop, MethodDefinitionKind::Method)
                .unwrap_or_else(|| format!("{cls}.static.{prop}"));
            if self.unsettled.contains(&fkey) {
                self.observe_args(&fkey, c);
                return Some(PENDING);
            }
        }
        let what = format!("`{cls}.{prop}`");
        if c.arguments.len() < sg.min_args || c.arguments.len() > sg.params.len() {
            self.err(
                c.span,
                format!("{what} takes {}..{} argument(s)", sg.min_args, sg.params.len()),
            );
        }
        // `sig_result` rather than `sg.ret`: a generator's body
        // returns nothing and what a call to one answers is the state
        // machine, exactly as for a free `function*`.
        let out = self.inferred_call_result(&sg);
        let static_key = format!("{cls}.static.{prop}");
        let picked = self.matching_overload_set(c, prop, &static_key, hint);
        let dts_narrow = self.matching_dts_generic(c, &static_key, &sg, hint);
        let answered = self.tc_call_args_min(c, &sg.params, sg.min_args, out.clone(), &what);
        // The overload the call matched answers, as an instance
        // method's does, and the builder reads the implementation's
        // answer down to it.
        if let Some(picked) = picked {
            let narrow = overload_result(&sg, &picked);
            if narrow != out {
                self.record_narrow_result(c.node_id(), c.span, &out, &narrow);
                return Some(narrow);
            }
        }
        if let Some(narrow) = dts_narrow
            && narrow != out
            && !matches!(narrow, Ty::Error | Ty::Any | Ty::Unknown)
        {
            self.record_narrow_result(c.node_id(), c.span, &out, &narrow);
            return Some(narrow);
        }
        Some(answered)
    }

    fn tc_member_call(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
        hint: Option<&Ty>,
    ) -> Ty {
        // `super.m(...)` above a class over a runtime value: the call is the
        // value's own, read at the value's type rather than at `super`'s.
        let mut super_native: Option<Ty> = None;
        let prop = m.property.name.as_str().to_string();
        if matches!(&m.object, Expression::Super(_)) {
            // `super.m(...)` bypasses the vtable and calls the base body.
            let cls = match self.cur_fn.clone() {
                Some(FnKey::Method(c, _)) | Some(FnKey::Ctor(c)) => c,
                _ => {
                    self.err(m.span, "`super` is only valid inside a class");
                    return Ty::Error;
                }
            };
            let base = self.a.classes.get(&cls).and_then(|ci| ci.base.clone());
            match base {
                Some(base) => {
                    if !self.a.classes[&base].methods.contains_key(&prop)
                        && let Some(t) = self.tc_generic_method_call(c, &base, &prop, hint)
                    {
                        return t;
                    }
                    let Some(sig) = self.a.classes[&base].methods.get(&prop).cloned() else {
                        self.err(m.span, format!("`{base}` has no method `{prop}`"));
                        return Ty::Error;
                    };
                    if self.probing && self.unsettled.contains(&sig.ll_name) {
                        self.observe_args(&sig.ll_name, c);
                        return PENDING;
                    }
                    self.tc_call_args_rest(c, &sig.params, sig.min_args, sig.rest, "`super` method");
                    return self.inferred_call_result(&sig);
                }
                // Above a class over a runtime value is the value, whose
                // member is the runtime's on this same pointer.
                None => match self.a.classes.get(&cls).and_then(|ci| ci.native.clone()) {
                    Some(native) => super_native = Some(native),
                    None => {
                        self.err(m.span, format!("`{cls}` has no base class"));
                        return Ty::Error;
                    }
                },
            }
        }
        if let Some(dep) = self.module_of(&m.object) {
            return self.tc_module_member_call(dep, &prop, c, m, hint);
        }
        // `util.types.isDate(x)`, whose object is a namespace inside a
        // module rather than a module. The surface is named for the whole
        // path, so nothing else has to know it is nested, and the chain is
        // walked rather than one level of it matched: `os.constants` holds
        // namespaces of its own.
        if matches!(&m.object, Expression::StaticMemberExpression(_))
            && self.global_name(&m.object).is_none()
            && let Some(nested) = self.namespace_of(&m.object)
        {
            return self.tc_surface_call(nested, &prop, c, m.span);
        }
        if let Some(cls) = self.class_value(&m.object) {
            if let Some(answered) = self.tc_static_call(&cls, &prop, c, hint) {
                return answered;
            }
            // A class the compiler synthesised can also be a surface
            // in the table: `Error` is both, so `Error.isError` has a
            // line in `src/api/error.rs` and no static method here.
            // Without this the table half was unreachable, and every
            // member of it answered "declared but not implemented"
            // whether or not it was built.
            if crate::api::find(&cls, &prop).is_some() {
                return self.tc_surface_call(&cls, &prop, c, m.span);
            }
            // A static field holding a function, `static once = once`, is
            // called through the value it holds, as a field of an instance is.
            if let Some(crate::infer::StaticMember::Field(_, f)) = self.a.static_member(&cls, &prop)
                && matches!(f.ty.inner(), Ty::Fn(_))
            {
                return self.tc_value_call(c, hint);
            }
            return self.static_member_ty(&cls, &prop, m.span);
        }
        if let Some(g) = self.global_name(&m.object) {
            // A static a program added, which is the instance case
            // pointed at `XConstructor` instead of at `X`. Before the
            // table's own arms, because those are a `match` on the name
            // with a refusal at the end of each: an extension is not on
            // any of them, and a name the table already has was skipped
            // where it was declared.
            if let Some(key) = self.static_extension_for(&g, &prop, c) {
                let Some(sig) = self.a.fns.get(&key).cloned() else { return Ty::Error };
                let what = format!("`{g}.{prop}`");
                return self.tc_sig_call(c, &sig, &what);
            }
            // In JS units, `Object.freeze`, `Object.defineProperties`, and
            // `Object.defineProperty` on dynamic/JS objects are common library
            // idioms (immutable snapshot returns, property descriptors on
            // dicts/functions/classes). Keep `.ts` refusals intact for the ledger.
            if g == "Object" && self.graph.unit(self.file).program.source_type.is_javascript() {
                match prop.as_str() {
                    "freeze" if c.arguments.len() == 1 => {
                        if let Some(e) = c.arguments[0].as_expression() {
                            return self.tc_expr(e, hint);
                        }
                    }
                    "defineProperties" if c.arguments.len() == 2 => {
                        let target = c.arguments[0]
                            .as_expression()
                            .map(|e| self.tc_expr(e, hint))
                            .unwrap_or(Ty::Any);
                        if let Some(e) = c.arguments[1].as_expression() {
                            self.tc_expr(e, None);
                        }
                        return target;
                    }
                    "defineProperty" if c.arguments.len() == 3 => {
                        let target = c.arguments[0]
                            .as_expression()
                            .map(|e| self.tc_expr(e, hint))
                            .unwrap_or(Ty::Any);
                        if let Some(e) = c.arguments[1].as_expression() {
                            self.tc_expr(e, Some(&Ty::Str));
                        }
                        if let Some(e) = c.arguments[2].as_expression() {
                            self.tc_expr(e, None);
                        }
                        return target;
                    }
                    _ => {}
                }
            }
            // The table is the inventory of the whole surface, including
            // what is declared and not built. Reaching one of those is an
            // error naming it rather than a member that is silently not
            // there, which is the difference between a gap and a mystery.
            if let Some(entry) = crate::api::find(&g, &prop)
                && let Some(why) = entry.lower.unbuilt(&g, &prop)
            {
                self.err(m.span, why);
                return (entry.ret)(&Ty::Void);
            }
            match g.as_str() {
                "globalThis" | "global" if crate::api::find("globalThis", &prop).is_none() => {
                    if prop == "Array" {
                        return self.tc_array_ctor(
                            c.span,
                            c.type_arguments.as_deref(),
                            &c.arguments,
                            hint,
                        );
                    }
                    if let Some(t) = self.tc_global_fn_call(&prop, c) {
                        return t;
                    }
                    if self.graph.unit(self.file).program.source_type.is_javascript() && c.optional {
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, None);
                            }
                        }
                        return Ty::Undef;
                    }
                    return self.tc_surface_call("globalThis", &prop, c, m.span);
                }
                "global" => {
                    return self.tc_surface_call("globalThis", &prop, c, m.span);
                }
                // `Object.assign(C.prototype, proto)`, which is how a
                // program writes members onto a class after declaring
                // it: each enumerable property of the source becomes a
                // prototype slot of the class, held once per class and
                // read by an instance with no member of the name.
                "Object" if prop == "assign" && self.prototype_target(c).is_some() => {
                    return self.tc_proto_assign(c);
                }
                // `Object.create(P)` with `P` a prototype object laid out
                // as a class: an instance of it, its fields what the program
                // writes onto it next.
                "Object"
                    if prop == "create"
                        && self.a.created.contains_key(&c.node_id())
                        && !(matches!(hint.map(Ty::inner), Some(Ty::Dict(_))) && c.arguments.len() == 1) =>
                {
                    if let Some(e) = c.arguments[0].as_expression() {
                        self.tc_expr(e, None);
                    }
                    let class = self.a.created[&c.node_id()].clone();
                    if !self.type_params.is_empty() {
                        let target = hint.cloned().or_else(|| {
                            let r = self.cur_ret();
                            (r != Ty::Void).then_some(r)
                        });
                        if let Some(target) = target
                            && let Ty::Shape(tidx) | Ty::Iface(tidx) = target.inner()
                            && let Some(tshape) = self.a.shapes.get(*tidx as usize).cloned()
                            && let Some(mut ci) = self.a.classes.get(&class).cloned()
                        {
                            let mut changed = false;
                            for f in &mut ci.fields {
                                if matches!(f.ty.inner(), Ty::Map(..) | Ty::Set(_))
                                    && let Some((_, tf)) = tshape.field(&f.name)
                                    && matches!(tf.ty.inner(), Ty::Map(..) | Ty::Set(_))
                                    && f.ty != tf.ty
                                {
                                    f.ty = tf.ty.clone();
                                    changed = true;
                                }
                            }
                            if changed {
                                let specialized = format!("{class}${}", self.scope);
                                ci.name = specialized.clone();
                                self.forget_members(&specialized);
                                if !self.a.class_order.contains(&specialized) {
                                    self.a.class_order.push(specialized.clone());
                                }
                                self.a.classes.insert(specialized.clone(), ci);
                                if let Some(parent) = self.a.proto_parents.get(&class).cloned() {
                                    self.a.proto_parents.insert(specialized.clone(), parent);
                                }
                                if self.a.observed_class_properties.contains(&class) {
                                    self.a.observed_class_properties.insert(specialized.clone());
                                }
                                let bound: Vec<(String, String)> = self
                                    .a
                                    .bound_methods
                                    .iter()
                                    .filter(|((c, _), _)| c == &class)
                                    .map(|((_, m), target)| (m.clone(), target.clone()))
                                    .collect();
                                for (m, target) in bound {
                                    self.a.bound_methods.insert((specialized.clone(), m), target);
                                }
                                self.a
                                    .created_scoped
                                    .insert((self.scope, c.node_id()), specialized.clone());
                                self.constructed(&specialized);
                                return Ty::Class(specialized);
                            }
                        }
                    }
                    self.constructed(&class);
                    return Ty::Class(class);
                }
                // `Object.create(null)` without a contextual `Record` annotation
                // infers its value type from indexed writes when settled in the
                // probing rounds; JS units additionally fall back to
                // `Record<string, any>` rather than `Record<string, never>`.
                "Object"
                    if prop == "create"
                        && ((c.arguments.len() == 1
                            && c.arguments[0]
                                .as_expression()
                                .is_some_and(|e| matches!(e.without_parentheses(), Expression::NullLiteral(_))))
                            || (c.arguments.len() == 2
                                && c.arguments[0]
                                    .as_expression()
                                    .is_some_and(|e| matches!(e.without_parentheses(), Expression::NullLiteral(_)))
                                && c.arguments[1].as_expression().is_some_and(|e| {
                                    matches!(
                                        e.without_parentheses(),
                                        Expression::Identifier(id) if id.name == "undefined"
                                    ) || matches!(
                                        e.without_parentheses(),
                                        Expression::UnaryExpression(u) if u.operator == UnaryOperator::Void
                                    )
                                }))) =>
                {
                    let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
                    if is_js && !hint.is_some_and(|h| matches!(h.inner(), Ty::Dict(_))) {
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, None);
                            }
                        }
                        if let Some(h) = hint
                            && matches!(h.inner(), Ty::Shape(_))
                        {
                            return h.inner().clone();
                        }
                        return self
                            .settled_container(c.node_id(), crate::infer::fill::Empty::Dict)
                            .unwrap_or_else(|| Ty::Dict(Arc::new(Ty::Any)));
                    }
                    if !is_js
                        && hint.is_none()
                        && let Some(settled) = self.settled_container(c.node_id(), crate::infer::fill::Empty::Dict)
                    {
                        for arg in &c.arguments {
                            if let Some(e) = arg.as_expression() {
                                self.tc_expr(e, None);
                            }
                        }
                        return settled;
                    }
                    return self.tc_surface_call(&g, &prop, c, m.span);
                }
                // `Symbol.for("s")` with the key written out is one
                // symbol, the registry's, and its type says which: a
                // `unique symbol` under the spelling `[k]` names a slot
                // by. The call still runs; only the answer narrows.
                "Symbol" if prop == "for" && crate::infer::symbol_for_key(c).is_some() => {
                    let name = crate::infer::symbol_for_key(c).expect("checked");
                    self.tc_surface_call(&g, &prop, c, m.span);
                    return Ty::UniqueSym(name);
                }
                // What `stringify` takes is any type at all and what it
                // answers depends on which, so neither half is a line of
                // table: this checks the argument is a type the walk can
                // write, and `build.rs` emits the walk.
                "JSON" if prop == "stringify" => return self.json_stringify(c, m.span, hint),
                "JSON" if prop == "parse" => {
                    if c.arguments.is_empty() || c.arguments.len() > 2 {
                        self.err(
                            c.span,
                            format!("`JSON.parse` expects 1 or 2 argument(s), got {}", c.arguments.len()),
                        );
                    }
                    if let Some(arg0) = c.arguments.first().and_then(|a| a.as_expression()) {
                        let got = self.tc_expr(arg0, Some(&Ty::Str));
                        self.check_assign(arg0.span(), &got, &Ty::Str);
                    }
                    if let Some(arg1) = c.arguments.get(1).and_then(|a| a.as_expression()) {
                        let ctx_shape = self.json_reviver_context_shape();
                        let want = crate::api::json::holder_callback_with_ctx(ctx_shape);
                        let got = self.tc_expr(arg1, Some(&want));
                        let want = want.opt_with(crate::ty::Nullish::BOTH);
                        self.check_assign(arg1.span(), &got, &want);
                    }
                    return Ty::Unknown;
                }
                // The same reading `import { dlopen }` reaches, under the
                // other spelling. What it answers is a record of the
                // symbols the call wrote, which no signature can describe.
                "ffi" if prop == "dlopen" => return self.tc_ffi_dlopen(c, m.span),
                // The members whose whole job is a counter or a label
                // table come off the table like any other; only the ones
                // that print their arguments are checked here, because
                // what console refuses to print is part of its surface.
                "console"
                    if crate::api::find("console", &prop).is_some_and(|m| {
                        matches!(m.lower, crate::api::Lower::Rt(..))
                    }) =>
                {
                    let entry = crate::api::find("console", &prop).expect("checked");
                    let sg = self.api_signature(entry, &Ty::Void, c.span);
                    let n = c.arguments.len();
                    if !sg.variadic && n > sg.params.len() {
                        self.err(
                            c.span,
                            format!(
                                "`console.{prop}` takes at most {} argument(s), got {n}",
                                sg.params.len()
                            ),
                        );
                    }
                    for (arg, want) in c.arguments.iter().zip(&sg.params) {
                        if let Some(e) = arg.as_expression() {
                            self.tc_expr(e, Some(want));
                        }
                    }
                    return sg.ret;
                }
                "console"
                    if matches!(
                        prop.as_str(),
                        "log" | "error" | "warn" | "info" | "debug" | "dir"
                            | "group" | "groupCollapsed" | "assert"
                            | "table"
                    ) =>
                {
                    for arg in &c.arguments {
                        // A spread prints what it holds, one value an
                        // element, so what it has to be is a list of them.
                        if let Argument::SpreadElement(sp) = arg {
                            let t = self.tc_expr(&sp.argument, None);
                            if !matches!(t.inner(), Ty::Tuple(_)) {
                                self.spread_arg(sp, &t);
                            }
                            continue;
                        }
                        if let Some(e) = arg.as_expression() {
                            self.tc_expr(e, None);
                        }
                    }
                    return Ty::Void;
                }
                // `Array.isArray(x)` is a test whatever `x` is, which is
                // why it is here rather than in the table: a table member
                // declares what its parameter is, and this one accepts
                // every type there is. What it buys is the narrowing, and
                // that is where the answer is actually used.
                // Joint Iteration, which is ES2027. It is here rather
                // than in the table for the reason `Array.of` is: what it
                // answers is read off the argument's own elements, one
                // type per position, and a table line declares one
                // parameter type and one result. A `from` rule would see
                // the tuple where the argument is annotated as one, and
                // nothing where it is the array literal nearly every call
                // writes: TypeScript does not infer a tuple from
                // `[nums, strs]` either, it gets one because its signature
                // asks for it, and asking is what this arm does instead.
                // An enum is its constants and no object, so what these
                // three would read off the object JavaScript makes of one
                // is known here: the lists are constants too.
                "Object"
                    if matches!(prop.as_str(), "keys" | "values" | "entries")
                        && c.arguments.len() == 1
                        && c.arguments[0].as_expression().and_then(|e| self.enum_value(e)).is_some() =>
                {
                    let of = c.arguments[0].as_expression().and_then(|e| self.enum_value(e)).expect("tested by the guard");
                    let held = self.enum_object_value(&of);
                    return match prop.as_str() {
                        "keys" => Ty::Array(Arc::new(Ty::Str)),
                        "values" => Ty::Array(Arc::new(held)),
                        _ => {
                            let parts = vec![Ty::Str, held];
                            let shape = self.tuple_shape(&parts);
                            self.a.tuple_shape.insert(parts.clone(), shape);
                            self.a.tuple_shape_ids.insert(shape);
                            Ty::Array(Arc::new(Ty::Tuple(crate::ty::TupleTy::required(parts))))
                        }
                    };
                }
                "Iterator" if prop == "zip" || prop == "zipKeyed" => {
                    return self.tc_zip(c, prop.as_str(), m.span);
                }
                "Array" if prop == "isArray" => {
                    let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(c.span, "`Array.isArray` needs an argument");
                        return Ty::Bool;
                    };
                    self.tc_expr(e, None);
                    return Ty::Bool;
                }
                // `[a, b]` written the other way round. It exists in
                // JavaScript because `new Array(3)` means a length rather
                // than an element, and here the two are already spelled
                // apart; what it buys is that a program ported from
                // somewhere that used it still compiles.
                "Array" if prop == "of" => {
                    let mut inferred = match hint.map(Ty::inner) {
                        Some(Ty::Array(e)) => Some((**e).clone()),
                        _ => None,
                    };
                    for a in &c.arguments {
                        // A spread is its elements, the way it is in an
                        // array literal.
                        if let Argument::SpreadElement(sp) = a {
                            let held = self.tc_expr(&sp.argument, None);
                            let t = match held.inner() {
                                Ty::Tuple(parts) => {
                                    let parts = parts.clone();
                                    self.tuple_walk(&parts, sp.span, "a spread")
                                }
                                _ => self.spread_arg(sp, &held),
                            };
                            match &inferred {
                                Some(w) => self.check(sp.span, &t, w),
                                None => inferred = Some(t),
                            }
                            continue;
                        }
                        let Some(e) = a.as_expression() else { continue };
                        let t = self.tc_expr(e, inferred.as_ref());
                        match &inferred {
                            Some(w) => self.check(e.span(), &t, w),
                            None => inferred = Some(t),
                        }
                    }
                    let Some(t) = inferred else {
                        self.err(c.span, "`Array.of` with no arguments needs a type annotation");
                        return Ty::Array(Arc::new(Ty::Num));
                    };
                    return Ty::Array(Arc::new(t));
                }
                "Array" if prop == "from" => return self.tc_array_from(c, hint),
                // A typed array's `from` is `Array.from` into its width: the
                // same sources, the same map, and every element a number.
                name if prop == "from"
                    && let Some(p) = crate::ty::Prim::from_name(name)
                    && p != crate::ty::Prim::U8B
                    && p.elem_ty() != Ty::BigInt =>
                {
                    let got = self.tc_array_from(c, Some(&Ty::Array(Arc::new(Ty::Num))));
                    if let Ty::Array(e) = got.inner()
                        && !self.compatible(e, &Ty::Num)
                    {
                        self.err(c.span, format!("`{name}.from` stores numbers, and these are `{}`", self.a.show(e)));
                    }
                    return Ty::TypedArray(p);
                }
                // `ReadableStream.from(iterable)` takes an iterable of
                // anything and answers a stream of it, which is a chunk
                // type this compiler would have to be given rather than
                // read off a source.
                "ReadableStream" if prop == "from" => {
                    self.err(
                        m.span,
                        "`ReadableStream.from` is not built yet; `new ReadableStream({ start(c) { ... } })` is what enqueues a known sequence",
                    );
                    return Ty::ReadableStream(Arc::new(Ty::TypedArray(crate::ty::Prim::U8)));
                }
                // `URL.canParse` and `URL.parse`, which are the two ways
                // to ask without a `try`. The second answers `null` rather
                // than throwing, which is what makes it worth having.
                "URL" if prop == "canParse" || prop == "parse" => {
                    for i in 0..2 {
                        if let Some(e) = c.arguments.get(i).and_then(|a| a.as_expression()) {
                            let got = self.tc_expr(e, Some(&Ty::Str));
                            self.check(e.span(), &got, &Ty::Str);
                        }
                    }
                    if c.arguments.is_empty() {
                        self.err(m.span, format!("`URL.{prop}` needs a URL"));
                    }
                    if c.arguments.len() > 2 {
                        self.err(m.span, format!("`URL.{prop}` takes a URL and a base"));
                    }
                    return if prop == "canParse" {
                        Ty::Bool
                    } else {
                        Ty::Url.opt_with(crate::ty::Nullish::NULL)
                    };
                }
                // `Response.json(value, init)`: the value is whatever the
                // program serialises, and the init is the one `new Response`
                // takes, so it is checked as that one is.
                "Response" if prop == "json" => {
                    match c.arguments.first().and_then(|a| a.as_expression()) {
                        Some(e) => {
                            self.tc_expr(e, None);
                        }
                        None => self.err(m.span, "`Response.json` needs a value"),
                    }
                    if let Some(e) = c.arguments.get(1).and_then(|a| a.as_expression()) {
                        self.response_init(e);
                    }
                    if c.arguments.len() > 2 {
                        self.err(m.span, "`Response.json` takes a value and an init, and nothing after them");
                    }
                    return Ty::Response;
                }
                // Every `Date` static off the table, so adding one is
                // a line in `src/api/date.rs` and nothing here.
                "Date" => {
                    let Some(entry) = crate::api::find("Date", &prop) else {
                        self.err(m.span, format!("`Date.{prop}` is not a member of `Date`"));
                        return Ty::Error;
                    };
                    if let Some(why) = entry.lower.unbuilt("Date", &prop) {
                        self.err(m.span, why);
                        return Ty::Error;
                    }
                    let sg = self.api_signature(entry, &Ty::Void, c.span);
                    let n = c.arguments.len();
                    if n < sg.min || (!sg.variadic && n > sg.params.len()) {
                        self.err(
                            c.span,
                            format!(
                                "`Date.{prop}` takes {}..{} argument(s), got {n}",
                                sg.min,
                                sg.params.len()
                            ),
                        );
                    }
                    for (arg, want) in c.arguments.iter().zip(&sg.params) {
                        if let Some(e) = arg.as_expression() {
                            self.tc_expr(e, Some(want));
                        }
                    }
                    return sg.ret;
                }
                // The table is the whole of what these are, arity and
                // lowering together. `Math` used to be two lists that did
                // not agree: `log10` was declared as an intrinsic and
                // refused here, because this one had never heard of it.
                // Anything else with a static half joins by being declared,
                // rather than by growing an arm of its own here.
                other if crate::api::has_surface(other) => {
                    // The table is the whole of what these are, arity and
                    // lowering together. `Math` used to be two lists that
                    // did not agree: `log10` was declared as an intrinsic
                    // and refused here, because this one had never heard
                    // of it. Anything else with a static half joins by
                    // being declared, rather than by growing an arm of its
                    // own here.
                    return self.tc_surface_call(other, &prop, c, m.span);
                }
                _ => {}
            }
        }
        // A method that answers its receiver passes the position's own
        // hint down to it: `xs.fill(0)` is whatever `xs` is, so
        // `const xs: number[] = new Array(n).fill(0)` has the annotation
        // in hand where `new Array` needs it.
        let recv_hint = hint.filter(|h| crate::api::returns_self(h.inner(), &prop));
        let obj = match super_native {
            Some(native) => native,
            None => match self.any_receiver(&m.object, &prop) {
                Some(class) => class,
                None => self.tc_expr(&m.object, recv_hint),
            },
        };
        let obj = self.never_object(&m.object, obj);
        let opt_call = m.optional || c.optional;
        // A method read off a value that is only ever `undefined` or `null`,
        // in a branch the types say is never taken and that runs anyway where
        // their narrowing is wrong: node throws its `TypeError` at the read,
        // before an argument is evaluated, which is what the build emits. The
        // arguments are still typed for the build to have them, and the call
        // answers what the check stage says it does.
        if matches!(obj, Ty::Null | Ty::Undef) && !opt_call {
            for a in &c.arguments {
                if let Some(e) = a.as_expression() {
                    self.tc_expr(e, None);
                }
            }
            return self.checked_lowered(c.node_id(), c.span).filter(|t| *t != Ty::Error).unwrap_or(Ty::Never);
        }
        let obj = if matches!(obj, Ty::Null | Ty::Undef) {
            obj
        } else {
            self.read_through(&m.object, obj, opt_call, m.span, "`?.` or narrow it")
        };
        // `a?.m()` is typed as it is where it runs, on the value that is
        // there: the `undefined` of a chain that stopped is the whole
        // chain's, and its `ChainExpression` is what adds it.
        if let Ty::Module(dep) = obj.inner() {
            return self.tc_module_member_call(*dep, &prop, c, m, hint);
        }
        let recv = Self::member_receiver(&self.a, obj.widen_lits().inner().clone(), &prop);
        // `(x as T).m()` over a union `T` is a member of: node calls the `m`
        // of whatever `x` holds, which every member has.
        if let Expression::TSAsExpression(a) = m.object.without_parentheses()
            && let Some(inner) = self.a.ty.get(&a.expression.node_id()).cloned()
            && matches!(inner.inner(), Ty::Sum(_))
            && let Some(members) = self.a.tagged_members(inner.inner())
            && members.len() > 1
            && members.contains(&recv)
            && members.iter().all(|t| {
                crate::api::method(t, &prop).is_some()
                    || matches!(t, Ty::Class(k) if self.a.classes.get(k).is_some_and(|ci| ci.methods.contains_key(&prop)))
            })
        {
            let mut results = Vec::new();
            let mut answer = Ty::Error;
            for member in &members {
                let t = match member {
                    Ty::Class(k) => {
                        let sig = self.a.classes[k].methods[&prop].clone();
                        let what = format!("`{k}.{prop}`");
                        self.tc_sig_call(c, &sig, &what)
                    }
                    other => {
                        let table = crate::api::method(other, &prop).expect("checked above");
                        self.tc_table_method(c, table, other, &prop)
                    }
                };
                if *member == recv {
                    answer = t.clone();
                }
                results.push((member.clone(), t));
            }
            self.a.union_calls.insert(c.node_id(), results);
            self.a.asserted_receivers.insert(c.node_id());
            return answer;
        }
        // A receiver an error has already been reported for. Saying so
        // again at every use is how one undefined name produced four
        // errors, three of them about the recovery type rather than about
        // anything the program wrote.
        if matches!(recv, Ty::Never | Ty::Error) {
            for a in &c.arguments {
                if let Some(e) = a.as_expression() {
                    self.tc_expr(e, None);
                }
            }
            return recv;
        }
        // A static method through the class as a value: `this.make()` in a
        // static body, `c.create()` on a `typeof Base`.
        if let Ty::Fn(sig) = &recv
            && let Some(cls) = crate::infer::class_constructed(sig)
        {
            // A generic static is picked while compiling, one body per set
            // of type arguments, so a class below declaring the name again
            // would be passed over where the value turns out to be it.
            if self.generic_statics.contains_key(&format!("{cls}.static.{prop}"))
                && let Some(below) = self.a.class_values(&cls).into_iter().find(|k| {
                    *k != cls && self.a.classes.get(k).is_some_and(|ci| ci.static_methods.contains_key(&prop))
                })
            {
                self.err(
                    m.span,
                    format!(
                        "`{prop}` is a static method with type parameters of its own, and this value \
                         may be `{below}`, which declares it again: which body runs is known only \
                         where the program runs, and a generic static through a class value is not \
                         built there"
                    ),
                );
                return Ty::Error;
            }
            if let Some(answered) = self.tc_static_call(&cls, &prop, c, hint) {
                return answered;
            }
        }
        // `matched[0].map(f)` over `A[] | B[]`: the callback is one closure,
        // typed against `A | B`, and each member's loop hands it its element
        // converted to that. The builder switches on the member, and the
        // array a callback takes third is the union it was read as.
        let mut whole: Option<Ty> = None;
        let recv = crate::api::inherited_receiver(&recv, &prop).unwrap_or(recv);
        let recv = match self.array_union_elem(&recv, &prop, c) {
            Some(elem) => {
                whole = Some(recv);
                self.a.array_union_calls.insert((self.scope, c.node_id()));
                Ty::Array(Arc::new(elem))
            }
            None => recv,
        };
        let in_table = crate::api::method(&recv, &prop).is_some();
        let recv = match recv {
            Ty::Tuple(items) if !in_table => match self.tuple_receiver(c, m, &items, &prop) {
                Some(array) => array,
                None => return Ty::Error,
            },
            other => other,
        };

        // Methods whose result type comes from a callback have to type the
        // callback first, so they are not in the signature table.
        let third = whole.unwrap_or_else(|| recv.clone());
        if let Ty::Array(elem) = &recv {
            let e = (**elem).clone();
            match prop.as_str() {
                "map" => {
                    // What the call is being read as decides what the
                    // callback answers. Without it a callback returning
                    // one of two shapes builds a union, and an array of a
                    // union is a payload of tagged cells where an array of
                    // the wider shape is a payload of pointers: sound to
                    // assign in TypeScript and a different thing at run
                    // time. With it the literal is built at the wider
                    // layout in the first place and there is no union.
                    let want = hint
                        .and_then(|h| h.inner().clone().into_elem())
                        .unwrap_or(Ty::Never);
                    // The array itself is the third parameter, which is
                    // node's own signature and which a callback declaring
                    // one reads. The loop passes it only where the
                    // callback declared it, so nothing costs an argument
                    // for a parameter it does not have.
                    let hint = Ty::Fn(Arc::new(crate::ty::FnTy::new(
                        vec![e, Ty::Num, third],
                        want,
                    )));
                    let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(c.span, "`map` needs a callback");
                        return Ty::Error;
                    };
                    let got = self.tc_expr(cb, Some(&hint));
                    let Ty::Fn(f) = got.inner() else {
                        self.err(cb.span(), "`map` needs a function");
                        return Ty::Error;
                    };
                    return Ty::Array(Arc::new(f.ret.clone()));
                }
                "reduce" | "reduceRight" => {
                    let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(c.span, format!("`{prop}` needs a callback"));
                        return Ty::Error;
                    };
                    let acc = match c.arguments.get(1).and_then(|a| a.as_expression()) {
                        Some(init) => self.reduce_accumulator(c, init, hint),
                        None => e.clone(),
                    };
                    let hint = Ty::Fn(Arc::new(crate::ty::FnTy::new(
                        vec![acc.clone(), e, Ty::Num, third],
                        acc.clone(),
                    )));
                    let got = self.tc_expr(cb, Some(&hint));
                    self.check_assign(cb.span(), &got, &hint);
                    return acc;
                }
                "find" | "findLast" => {
                    let hint = Ty::Fn(Arc::new(crate::ty::FnTy::new(
                        vec![e.clone(), Ty::Num, third],
                        Ty::Bool,
                    )));
                    let mut out = e.clone();
                    if let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) {
                        let got = self.tc_expr(cb, Some(&hint));
                        self.check_assign(cb.span(), &got, &hint);
                        if let Some(proved) = self.find_predicate_ty(cb, &e) {
                            out = proved;
                        }
                    }
                    return out.opt();
                }
                // The callback decides what comes out, and `flatMap`
                // flattens one level of it. TypeScript's own signature
                // takes `U | U[]`, and both are answered here: which of
                // them was written is what the callback's return type
                // says, so the flatten is decided at compile time and
                // there is no test at run time.
                "flatMap" => {
                    let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(c.span, "`flatMap` needs a callback");
                        return Ty::Error;
                    };
                    let want = hint.and_then(|h| h.inner().clone().into_elem());
                    let cbh = Ty::Fn(Arc::new(crate::ty::FnTy::new(
                        vec![e, Ty::Num, third],
                        flat_map_answer(cb, want),
                    )));
                    let got = self.tc_expr(cb, Some(&cbh));
                    let Ty::Fn(f) = got.inner() else {
                        self.err(cb.span(), "`flatMap` needs a function");
                        return Ty::Error;
                    };
                    return match f.ret.inner() {
                        Ty::Array(inner) => Ty::Array(Arc::clone(inner)),
                        other => Ty::Array(Arc::new(other.clone())),
                    };
                }
                // The depth has to be written out, because it is what the
                // result type is: `flat()` of a `T[][]` is a `T[]` and
                // `flat(2)` of a `T[][][]` is the same `T[]`, and a depth
                // computed at run time would leave the answer unspellable.
                "flat" => {
                    // Read off the syntax rather than off the type,
                    // because the depth *is* the result type here: a
                    // number arrived at by arithmetic would leave the
                    // answer unspellable, so it has to be written out.
                    let depth = match c.arguments.first().and_then(|a| a.as_expression()) {
                        None => 1i64,
                        Some(Expression::NumericLiteral(n)) => n.value as i64,
                        Some(Expression::Identifier(id)) if id.name == "Infinity" => i64::MAX,
                        Some(d) => {
                            self.tc_expr(d, None);
                            self.err(
                                d.span(),
                                "`flat` here needs its depth written out as a number \
                                 or `Infinity`: what it flattens to is what the depth says",
                            );
                            1
                        }
                    };
                    let mut out = Ty::Array(Arc::new(e));
                    for _ in 0..depth {
                        match out.inner().clone().into_elem() {
                            Some(inner @ Ty::Array(_)) => out = inner,
                            // An array of tuples flattens to what the
                            // positions hold between them, one level and no
                            // further: `Object.entries(o).flat()` is a list
                            // of each name and each value.
                            Some(Ty::Tuple(items)) if !items.is_empty() => {
                                let mut held = UnionParts::default();
                                for item in items.iter() {
                                    self.collect_member(item.clone(), &mut held);
                                }
                                out = Ty::Array(Arc::new(self.assemble_union(c.span, held)));
                                break;
                            }
                            Some(_) | None => break,
                        }
                    }
                    return out;
                }
                // Two numbers and then elements, which is not a shape one
                // line of the table can spell.
                "splice" | "toSpliced" => {
                    for i in 0..2 {
                        let Some(a) = c.arguments.get(i).and_then(|a| a.as_expression())
                        else {
                            continue;
                        };
                        let t = self.tc_expr(a, Some(&Ty::Num));
                        self.check_assign(a.span(), &t, &Ty::Num);
                    }
                    if c.arguments.is_empty() {
                        self.err(c.span, format!("`{prop}` needs a start index"));
                    }
                    for a in c.arguments.iter().skip(2) {
                        let Some(a) = a.as_expression() else { continue };
                        let t = self.tc_expr(a, Some(&e));
                        self.check_assign(a.span(), &t, &e);
                    }
                    // `splice` answers what it took out and `toSpliced`
                    // answers the array it did not change.
                    return Ty::Array(Arc::new(e));
                }
                _ => {}
            }
        }

        // The four iterator helpers whose result comes from a callback,
        // which is the same reason the array ones are here rather than in
        // the table. `filter`, `take`, `drop`, `toArray`, `forEach`,
        // `some` and `every` say what they answer from the receiver alone
        // and are lines in `src/api/iterator.rs`.
        if let Ty::Iter(elem) = &recv {
            let e = (**elem).clone();
            match prop.as_str() {
                "map" => {
                    let want = match hint.map(crate::api::elem_of) {
                        Some(t) if t != Ty::Num => t,
                        _ => Ty::Never,
                    };
                    let cbh = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![e, Ty::Num], want)));
                    let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(c.span, "`map` needs a callback");
                        return Ty::Error;
                    };
                    let got = self.tc_expr(cb, Some(&cbh));
                    let Ty::Fn(f) = got.inner() else {
                        self.err(cb.span(), "`map` needs a function");
                        return Ty::Error;
                    };
                    return Ty::Iter(Arc::new(f.ret.clone()));
                }
                // One level, exactly as the array one flattens: a callback
                // answering `U[]` is flattened and one answering `U` is
                // not, and which of the two it wrote is what decides it.
                "flatMap" => {
                    let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) else {
                        self.err(c.span, "`flatMap` needs a callback");
                        return Ty::Error;
                    };
                    let want = match hint.map(crate::api::elem_of) {
                        Some(t) if t != Ty::Num => Some(t),
                        _ => None,
                    };
                    let cbh = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![e, Ty::Num], flat_map_answer(cb, want))));
                    let got = self.tc_expr(cb, Some(&cbh));
                    let Ty::Fn(f) = got.inner() else {
                        self.err(cb.span(), "`flatMap` needs a function");
                        return Ty::Error;
                    };
                    return match f.ret.inner() {
                        Ty::Array(inner) => Ty::Iter(Arc::clone(inner)),
                        other => Ty::Iter(Arc::new(other.clone())),
                    };
                }
                "reduce" => {
                    let Some(init) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
                        self.err(c.span, "`reduce` needs an initial value here");
                        return Ty::Error;
                    };
                    let acc = self.reduce_accumulator(c, init, hint);
                    let hint = Ty::Fn(Arc::new(crate::ty::FnTy::new(
                        vec![acc.clone(), e, Ty::Num],
                        acc.clone(),
                    )));
                    if let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) {
                        let got = self.tc_expr(cb, Some(&hint));
                        self.check_assign(cb.span(), &got, &hint);
                    }
                    return acc;
                }
                "find" => {
                    let hint = Ty::Fn(Arc::new(crate::ty::FnTy::new(
                        vec![e.clone(), Ty::Num],
                        Ty::Bool,
                    )));
                    let mut out = e.clone();
                    if let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) {
                        let got = self.tc_expr(cb, Some(&hint));
                        self.check_assign(cb.span(), &got, &hint);
                        if let Some(proved) = self.find_predicate_ty(cb, &e) {
                            out = proved;
                        }
                    }
                    return out.opt();
                }
                _ => {}
            }
        }

        // A typed array's element is a `number` whatever its width, so
        // every callback method it has can be spelled in the table except
        // these two: an accumulator is the callback's to decide and no
        // signature can say what it will be.
        if let Ty::TypedArray(p) = &recv
            && matches!(prop.as_str(), "reduce" | "reduceRight")
        {
            let Some(cb) = c.arguments.first().and_then(|a| a.as_expression()) else {
                self.err(c.span, format!("`{prop}` needs a callback"));
                return Ty::Error;
            };
            let e = p.elem_ty();
            let acc = match c.arguments.get(1).and_then(|a| a.as_expression()) {
                Some(init) => self.reduce_accumulator(c, init, hint),
                None => e.clone(),
            };
            let hint = Ty::Fn(Arc::new(crate::ty::FnTy::new(
                vec![acc.clone(), e, Ty::Num],
                acc.clone(),
            )));
            let got = self.tc_expr(cb, Some(&hint));
            self.check_assign(cb.span(), &got, &hint);
            return acc;
        }

        // `p.then(f)` is `await` through a different door: it becomes a
        // task that awaits `p` and calls `f`, so there is one suspension
        // mechanism rather than two. The chained promise is the task's own.
        if let Ty::Promise(v) = &recv {
            let value = (**v).clone();
            if prop == "then" || prop == "catch" {
                return self.promise_reaction_ty(c, m, &prop, &value, hint);
            }
            if prop == "finally" {
                // `Never` leaves what the callback answers to its body, which
                // decides what the reaction does with it: a promise is waited
                // on before the chain settles and anything else is let go.
                let cb = Ty::Fn(Arc::new(crate::ty::FnTy::new(vec![], Ty::Never)));
                let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                    self.err(m.span, "`finally` takes a callback");
                    return Ty::Error;
                };
                let got = self.tc_expr(e, Some(&cb));
                let Ty::Fn(f) = got.inner() else {
                    self.err(e.span(), format!("`finally` takes a function, found `{}`", self.a.show(&got)));
                    return Ty::Error;
                };
                if !f.params.is_empty() {
                    self.err(e.span(), "`finally`'s callback takes no arguments");
                }
                if matches!(f.ret.inner(), Ty::Unknown | Ty::Any) {
                    self.awaits_unknown();
                }
                return Ty::Promise(Arc::new(value));
            }
        }

        // Only the two names these arms answer. A signal also has a
        // listener, and that one is in `src/api/signal.rs` because an
        // event's listener signature is looked up by surface; a guard on
        // the receiver alone swallowed it before the table was reached.
        if matches!(recv, Ty::Controller | Ty::Signal)
            && matches!(prop.as_str(), "abort" | "throwIfAborted")
        {
            return self.tc_abort_method(&recv, &prop, c, m.span);
        }

        if let Ty::Group(t) = &recv {
            let elem = (**t).clone();
            match prop.as_str() {
                "spawn" => {
                    // A thunk rather than a promise, so the group is what
                    // decides when the work starts. It starts it now,
                    // because calling an async function runs it to its
                    // first suspension point and that is what everything
                    // else here does.
                    let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(
                        vec![],
                        Ty::Promise(Arc::new(elem)),
                    )));
                    match c.arguments.first().and_then(|a| a.as_expression()) {
                        Some(e) => {
                            let got = self.tc_expr(e, Some(&want));
                            self.check_assign(e.span(), &got, &want);
                        }
                        None => self.err(m.span, "`spawn` needs a function to run"),
                    }
                    return Ty::Void;
                }
                "collect" => {
                    if !c.arguments.is_empty() {
                        self.err(m.span, "`collect` takes no arguments");
                    }
                    return Ty::Promise(Arc::new(Ty::Array(Arc::new(elem))));
                }
                _ => {
                    self.err(m.span, crate::api::receiver_refusal(&recv, &prop).unwrap_or_else(
                || format!("`{}` has no method `{prop}`", self.a.show(&recv))));
                    return Ty::Error;
                }
            }
        }

        // The same `{ value, done }` an async generator's `next()`
        // answers, because it is the same question: one more or the end.
        if let Ty::StreamReader(t) = &recv
            && prop == "read"
        {
            if !c.arguments.is_empty() {
                self.err(
                    m.span,
                    "`read` with a view is the BYOB reader, which is not built yet",
                );
            }
            let step = self.native_step_type(t, Ty::Undef);
            return Ty::Promise(Arc::new(step));
        }

        if let Ty::ReadableStream(t) = &recv
            && prop == "getReader" && !c.arguments.is_empty()
        {
            self.err(
                m.span,
                "`getReader({ mode: \"byob\" })` is the BYOB reader, which is not built yet: `read(view)` answers a view over the caller's own buffer, and that is the aliasing question `subarray` also waits on",
            );
            return Ty::StreamReader(Arc::clone(t));
        }

        // `pipeThrough` is the one member of a stream whose answer depends
        // on its argument rather than on its receiver, so the table cannot
        // spell it: `ReadableStream<In>` through a `TransformStream<In,
        // Out>` is a `ReadableStream<Out>`, and the encoding streams are
        // transforms whose two halves differ.
        if let Ty::ReadableStream(t) = &recv
            && prop == "pipeThrough"
        {
            let elem = (**t).clone();
            let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
                self.err(m.span, "`pipeThrough` needs a transform to pipe through");
                return Ty::ReadableStream(Arc::new(elem));
            };
            let got = self.tc_expr(e, None);
            let (takes, gives) = match got.inner() {
                Ty::TransformStream(..) | Ty::TextDecoderStream | Ty::TextEncoderStream => {
                    (crate::api::in_of(&got), crate::api::out_of(&got))
                }
                // Any pair of the two halves, which is all the Streams
                // Standard asks of the argument.
                other => match (
                    self.a.data_member(&got, "writable").as_ref().map(Ty::inner),
                    self.a.data_member(&got, "readable").as_ref().map(Ty::inner),
                ) {
                    (Some(Ty::WritableStream(takes)), Some(Ty::ReadableStream(gives))) if !got.is_opt() => {
                        ((**takes).clone(), (**gives).clone())
                    }
                    _ => {
                        self.err(
                            e.span(),
                            format!("`pipeThrough` takes a `readable` and a `writable` to pipe through; this is a {}", self.a.show(other)),
                        );
                        return Ty::ReadableStream(Arc::new(elem));
                    }
                },
            };
            if takes != elem {
                self.err(
                    e.span(),
                    format!("this transform takes a {takes} and the stream carries a {}", self.a.show(&elem)),
                );
            }
            if c.arguments.len() > 1 {
                self.err(m.span, "`pipeThrough` takes a transform and its options, and the options are not built yet");
            }
            return Ty::ReadableStream(Arc::new(gives));
        }

        // `decode(bytes, { stream: true })`. The option is read off the
        // literal at the call site, exactly as the constructor's two are,
        // so the second argument is an object here rather than the flag it
        // becomes.
        if recv == Ty::TextDecoder && prop == "decode" {
            if let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) {
                let want = Ty::TypedArray(crate::ty::Prim::U8);
                let got = self.tc_expr(e, Some(&want));
                let held = got.inner().clone();
                let members = self.a.tagged_members(&held).unwrap_or_else(|| vec![held]);
                if !members.iter().all(|m| self.a.buffer_source(m) || matches!(m, Ty::Undef)) {
                    self.err(
                        e.span(),
                        format!("`decode` takes an `ArrayBuffer` or a view of one, and this is a `{}`", self.a.show(&got)),
                    );
                }
            }
            if let Some(e) = c.arguments.get(1).and_then(|a| a.as_expression()) {
                self.check_dynamic_flag_options(e, &["stream"], "decode");
            }
            if c.arguments.len() > 2 {
                self.err(m.span, "`decode` takes bytes and its options, and nothing after them");
            }
            return Ty::Str;
        }

        // `db.function(name[, options], fn)`, whose callback's arity is
        // what the registration declares and so cannot be a table line.
        if recv.inner() == &Ty::Database && prop == "function" {
            return self.tc_sqlite_function(c, m.span);
        }
        if recv.inner() == &Ty::Database && prop == "aggregate" {
            return self.tc_sqlite_aggregate(c, m.span);
        }
        // The two that read a signature literal, which is `dlopen`'s
        // reading under other names.
        if recv.inner() == &Ty::Library && matches!(prop.as_str(), "getFunctions") {
            return self.tc_ffi_functions(c, m.span, false);
        }
        if recv.inner() == &Ty::Library && matches!(prop.as_str(), "getFunction") {
            return self.tc_ffi_functions(c, m.span, true);
        }
        if recv.inner() == &Ty::Library && prop == "registerCallback" {
            return self.tc_ffi_callback(c, m.span);
        }
        // `return(v)`, `throw(e)`, and `next(v)` on generators, async generators,
        // and iterators (shared with dynamic `described` calls via `tc_iter_or_gen_method`).
        if let Some(t) = self.tc_iter_or_gen_method(c, m, &prop, &recv) {
            return t;
        }
        if matches!(recv, Ty::AsyncGen(_) | Ty::Gen(..) | Ty::Iter(_))
            && (!matches!(recv, Ty::Iter(_)) || crate::api::method(&recv, &prop).is_none())
        {
            self.err(m.span, crate::api::receiver_refusal(&recv, &prop).unwrap_or_else(
            || format!("`{}` has no method `{prop}`", self.a.show(&recv))));
            return Ty::Error;
        }
        // A pattern's own members, and the string members that take one.
        // They are not in the table because what they lower to is the
        // matcher emitted for that pattern rather than a helper with the
        // arguments rearranged, and because `replace` means two different
        // things depending on whether its first argument is a pattern.
        if let Some(t) = self.tc_regex_call(&recv, &prop, c, m.span) {
            return t;
        }
        // A listener's signature is decided by the event name written at
        // the call, so it cannot come from the member's declared
        // parameters the way every other callback's does: `data` is handed
        // bytes and `close` is handed nothing, and one line of table
        // cannot say both.
        // Node's five spellings of two operations: `addListener` is `on`
        // and `removeListener` is `off`, which node documents as aliases
        // and programs use interchangeably.
        if matches!(
            prop.as_str(),
            "on" | "once"
                | "off"
                | "addListener"
                | "removeListener"
                | "addEventListener"
                | "removeEventListener"
        )
            && let Some(surface) = crate::api::surface_of(&recv) {
                let dom = crate::api::event::is_dom_method(&prop);
                if !crate::api::event::names_on(surface, dom).is_empty() {
                    return self.tc_listener(surface, &recv, c, &prop, m.span);
                }
            }
        // `wasi.start(m)` names a module rather than passing a value, so
        // its argument has no type to check against: what it has to be is
        // a namespace import of a `.wasm` file, and that is a question
        // about the specifier.
        if recv.inner() == &Ty::Wasi && matches!(prop.as_str(), "start" | "initialize") {
            let want = if prop == "start" { "_start" } else { "_initialize" };
            match c.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => match self.module_of(e) {
                    Some(Dep::Wasm(w)) => {
                        let inst = &self.a.wasm[w as usize];
                        let path = inst.path.clone();
                        // A component exports `wasi:cli/run`, which is
                        // what `start` calls; it has no reactor half.
                        if inst.entry.is_some() {
                            if want != "_start" {
                                self.err(m.span, format!("{path} is a command component, which has a `run` and no `_initialize`"));
                            }
                        } else if inst.module.export(want).is_none() {
                            self.err(m.span, format!("{path} exports no `{want}`"));
                        }
                    }
                    _ => self.err(
                        e.span(),
                        format!("`{prop}` takes a `.wasm` module imported as a namespace"),
                    ),
                },
                None => self.err(c.span, format!("`{prop}` needs the module to run")),
            }
            return Ty::Void;
        }
        // `wasi.handle(m, request)` names a component the same way, and
        // takes one ordinary argument after it.
        if recv.inner() == &Ty::Wasi && prop == "handle" {
            match c.arguments.first().and_then(|a| a.as_expression()) {
                Some(e) => match self.module_of(e) {
                    Some(Dep::Wasm(w)) => {
                        let inst = &self.a.wasm[w as usize];
                        if !matches!(&inst.entry, Some(en) if en.kind == crate::wasm::EntryKind::Handle) {
                            self.err(m.span, format!("{} exports no `wasi:http/handler`", inst.path));
                        }
                    }
                    _ => self.err(e.span(), "`handle` takes a `.wasm` component imported as a namespace"),
                },
                None => self.err(c.span, "`handle` needs the component and the request"),
            }
            match c.arguments.get(1).and_then(|a| a.as_expression()) {
                Some(e) => {
                    let got = self.tc_expr(e, Some(&Ty::Request));
                    if got.inner() != &Ty::Request && got != Ty::Error {
                        self.err(e.span(), format!("`handle` takes a `Request`; this is a {}", self.a.show(&got)));
                    }
                }
                None => self.err(c.span, "`handle` needs the request to hand the component"),
            }
            return Ty::Promise(Arc::new(Ty::Response));
        }
        // Every receiver surface is in the table now, so this is the only
        // place a method's signature comes from. A type the table does not
        // name falls through to the arms below, which is where the
        // iterator, generator, promise and group methods still are.
        if let Some(member) = crate::api::method(&recv, &prop) {
            return self.tc_table_method(c, member, &recv, &prop);
        }

        // A member the *program* added to that surface, which is the same
        // lookup one rung down: the table first, so a built member wins a
        // name a program also declared, and a program that declared one
        // anyway was refused where it declared it. `extend.rs` has the
        // whole mechanism.
        if let Some(key) = self.extension_for(&recv, &prop, c) {
            let Some(sig) = self.a.fns.get(&key).cloned() else { return Ty::Error };
            let what = format!("`{}.{prop}`", self.a.show(&recv));
            let t = self.tc_sig_call(c, &sig, &what);
            return t;
        }

        // A field holding a C function, which `dlopen` is what puts there.
        // It is not a method and not a closure: the signature travels on
        // the field's own type, so this is the one call form whose
        // parameter types are C's rather than TypeScript's.
        if let Some(sig) = self.foreign_field(&recv, &prop) {
            return self.tc_foreign_call(c, &sig, c.span);
        }
        if let Ty::Class(class) = &recv
            && !self.a.class_member_visible(class, &prop)
        {
            self.err(m.span, format!("`{class}` has no property `{prop}`"));
            return Ty::Error;
        }
        // A field holding a function is callable through the property that
        // names it. It is not a method: there is no receiver, and the call
        // goes through the closure the field holds.
        // A test that decided which member a field holds is what makes
        // the call legal. `typeof def.valueParser === "function"` proves
        // the function half of a union the layout still declares both
        // halves of, so the narrowed type of the path is asked before the
        // declaration.
        let declared = self.a.declared_field(&recv, &prop).map(|f| f.ty.clone());
        let narrowed = declared
            .as_ref()
            .and_then(|d| self.flow_ty(&c.callee, d).filter(|t| t != d));
        let proved = narrowed.clone().and_then(|t| match t.inner() {
            Ty::Fn(f) => Some((Arc::clone(f), t.is_opt())),
            _ => None,
        });
        if narrowed.is_none()
            && let Ty::Class(class) = &recv
            && let Some(t) = self.tc_generic_receiver_field_call(c, &class.clone(), &prop, hint)
        {
            return t;
        }
        // A field holding one of several functions, `handler: Handler |
        // MiddlewareHandler`: the call is through whichever it holds.
        if narrowed.is_none()
            && let Some(field) = declared.as_ref()
            && !field.is_opt()
            && let Some(members) = self.fn_sum_members(field)
        {
            return self.tc_fn_sum_call(c, &members);
        }
        // A field holding `any` (e.g. `{ offset: 0, func: null }` in JS) may
        // hold any closure at runtime; typecheck args as boxed `unknown` and
        // invoke dynamically through `call_field`.
        if declared.as_ref().is_some_and(|d| {
            matches!(d.peel_opt(), Ty::Any)
                || (self.graph.unit(self.file).program.source_type.is_javascript()
                    && matches!(d.inner(), Ty::Unknown))
        }) {
            for arg in &c.arguments {
                if let Some(e) = arg.as_expression() {
                    let at = self.tc_expr(e, None);
                    let _ = self.compatible(&at, &Ty::Unknown);
                } else if let Argument::SpreadElement(sp) = arg {
                    let at = self.tc_expr(&sp.argument, None);
                    let _ = self.compatible(&at, &Ty::Unknown);
                }
            }
            return Ty::Any;
        }
        if let Some((ft, declared_opt)) = proved.or_else(|| self.callable_field(&recv, &prop)) {
            if ft.construct && !ft.callable_constructor {
                self.err(c.span, "a constructor must be invoked with `new`");
                return Ty::Error;
            }
            // A test that ruled the field's `undefined` out is what makes
            // the call legal, so what decides is the narrowed type of the
            // path rather than what the layout declares. Reading only the
            // declaration meant `if (c.f === undefined) return;` did not
            // let `c.f()` through.
            // An optional method, `tag?(name)`, is a member rather than a
            // field, so the path is asked about it at its own type: a test
            // on `v.tag` proves `v.tag(name)` the way it proves a field.
            let optional = match &narrowed {
                Some(t) => t.nullish().is_some_and(|n| n.undef),
                None if declared_opt => {
                    let member = Ty::Fn(Arc::clone(&ft)).opt();
                    self.flow_ty(&c.callee, &member).is_none_or(|t| t.is_opt())
                }
                None => false,
            };
            // A rest parameter takes everything past the fixed ones, so
            // the check is the same one a call through a named function
            // makes. Checking argument against parameter by position
            // instead read `p.f("x", "y")` on a
            // `(...args: string[]) => number` as one `string` too many
            // and the first as a `string[]`, which is what
            // `Pipeable.pipe` is.
            let what = format!("`{prop}`");
            let args_errors = self.errors.len();
            self.tc_call_args_rest(c, &ft.params, ft.min_args, ft.rest, &what);
            // A field that may not hold a function has to be called with
            // `?.()`, and then the answer may be `undefined` too.
            if optional
                && !c.optional
                && !self.graph.unit(self.file).program.source_type.is_javascript()
            {
                self.err(c.span, format!("`{prop}` may be undefined; call it with `?.()`"));
            }
            // The signature the call matched, which is what it answers.
            // The same rule a call through a local makes, said here
            // because a field holding an overload set is reached by a
            // path of its own: `box.f(2, 3)` answered the widest and
            // `* 2` on it had a sum where a number was.
            let mut out = ft.ret.clone();
            if let Some(set) = ft.overloads
                && !(self.errors.len() > args_errors
                    && self.a.fn_sets.get(set as usize).is_some_and(|s| s.len() == 1))
                && let Ok(Some((i, inst))) = self.overload_call_fits(c, set, hint)
            {
                let answer = match inst {
                    Some(inst) => Some(inst.ret),
                    None => self.a.fn_sets.get(set as usize).and_then(|s| s.get(i)).map(|o| o.ret.clone()),
                };
                if let Some(answer) = answer
                    && answer != ft.ret
                {
                    out = answer;
                    self.record_narrow_result(c.node_id(), c.span, &ft.ret, &out);
                }
            }
            return if optional { out.opt() } else { out };
        }

        // A method on an object the addon made, whose signature is its
        // declaration's. The same call the wrapper for a free export is,
        // with the receiver handed over as `this`.
        if let Ty::Addon(cname) = &recv {
            let cname = cname.clone();
            let own = self.a.addon_classes.clone();
            let Some(mut sig) =
                self.a.classes.get(&cname).and_then(|ci| ci.methods.get(&prop)).cloned()
            else {
                self.err(m.span, format!("`{cname}` has no method `{prop}`"));
                return Ty::Error;
            };
            for p in sig.params.iter_mut() {
                *p = crate::infer::decl::addon_ty(p, &own);
            }
            sig.ret = crate::infer::decl::addon_ty(&sig.ret, &own);
            let what = format!("`{cname}.{prop}`");
            return self.tc_sig_call(c, &sig, &what);
        }
        // A table method on a union of surfaces that each have it: each
        // member's call typed as the call it is, the builder switching on
        // the member, `memos.delete(name)` over an array of four `Map`s.
        if matches!(recv.inner(), Ty::Sum(_) | Ty::Union(_))
            && let Some(members) = self.union_members_of(&recv)
            && let Some(table) = members.iter().map(|m| crate::api::method(m, &prop)).collect::<Option<Vec<_>>>()
        {
            let mut results = Vec::new();
            let mut parts = UnionParts::default();
            for (member, table) in members.iter().zip(table) {
                let t = self.tc_table_method(c, table, member, &prop);
                results.push((member.clone(), t.clone()));
                self.collect_member(t, &mut parts);
            }
            self.a.union_calls.insert(c.node_id(), results);
            return self.assemble_union(c.span, parts);
        }
        if let Some(callables) = self.union_callables(&recv, &prop) {
            let union_max = callables
                .iter()
                .map(|(_, callable)| match callable {
                    UnionCallable::Method(_, sig) => crate::ty::ArgumentTypes {
                        params: &sig.params,
                        min_args: sig.min_args,
                        rest: sig.rest,
                    }
                    .maximum_count()
                    .unwrap_or(usize::MAX),
                    UnionCallable::Field(ft, _) => crate::ty::ArgumentTypes {
                        params: &ft.params,
                        min_args: ft.min_args,
                        rest: ft.rest,
                    }
                    .maximum_count()
                    .unwrap_or(usize::MAX),
                })
                .max()
                .unwrap_or(0);
            let prev_cast_arity = self.cast_arity;
            self.cast_arity = Some(prev_cast_arity.map_or(union_max, |p| p.max(union_max)));
            let mut results = Vec::new();
            let mut any_opt = false;
            for (_, callable) in &callables {
                match callable {
                    UnionCallable::Method(class, sig) => {
                        self.check_overload_set(c, &prop, &format!("{class}.{prop}"), hint);
                        results.push(self.tc_sig_call(c, sig, &prop));
                    }
                    UnionCallable::Field(ft, declared_opt) => {
                        if ft.construct && !ft.callable_constructor {
                            self.err(c.span, "a constructor must be invoked with `new`");
                            results.push(Ty::Error);
                            continue;
                        }
                        if *declared_opt {
                            any_opt = true;
                        }
                        let what = format!("`{prop}`");
                        self.tc_call_args_rest(c, &ft.params, ft.min_args, ft.rest, &what);
                        let out = ft.ret.clone();
                        results.push(if *declared_opt && c.optional { out.opt() } else { out });
                    }
                }
            }
            self.cast_arity = prev_cast_arity;
            if any_opt
                && !c.optional
                && !self.graph.unit(self.file).program.source_type.is_javascript()
            {
                self.err(c.span, format!("`{prop}` may be undefined; call it with `?.()`"));
            }
            if let Some(first) = results.first()
                && results.iter().all(|result| result == first)
            {
                return first.clone();
            }
            let mut returns = UnionParts::default();
            for result in results {
                self.collect_member(result, &mut returns);
            }
            return self.assemble_union(c.span, returns);
        }
        let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
        let js_sum_any = is_js
            && matches!(recv.inner(), Ty::Sum(_))
            && self.a.tagged_members(recv.inner()).is_some_and(|ms| {
                ms.contains(&Ty::Described)
                    || ms.iter().any(|m| {
                        self.a.bound_method(m, &prop).is_some()
                            || crate::api::method(m, &prop).is_some()
                            || matches!(m, Ty::Shape(i) | Ty::Iface(i) if self.a.is_buffer_view(*i))
                    })
            });
        let recv_any = matches!(obj.peel_opt(), Ty::Any)
            || self.is_any_node(m.object.node_id(), &recv)
            || (matches!(recv.inner(), Ty::Unknown) && is_js)
            || js_sum_any;
        let described_sum = matches!(recv.inner(), Ty::Sum(u) if self.a.sums.get(*u as usize)
            .is_some_and(|s| s.members.contains(&Ty::Described)))
            && self.compatible(&recv, &Ty::Unknown);
        if (matches!(recv.inner(), Ty::Unknown | Ty::Any) || described_sum)
            && let Some(t) = self.tc_described_call(c, m, &prop, recv_any)
        {
            return t;
        }
        if recv_any {
            if js_sum_any {
                let _ = self.compatible(&recv, &Ty::Unknown);
            }
            for arg in &c.arguments {
                if let Some(e) = arg.as_expression() {
                    let t = self.tc_expr(e, None);
                    let _ = self.compatible(&t, &Ty::Unknown);
                }
            }
            self.a.any_calls.insert((self.scope, c.node_id()));
            return Ty::Any;
        }
        let Ty::Class(cname) = &recv else {
            if let Some(member) = crate::api::object_proto_method(&recv, &prop) {
                return self.tc_table_method(c, member, &recv, &prop);
            }
            self.err(m.span, crate::api::receiver_refusal(&recv, &prop).unwrap_or_else(
                || format!("`{}` has no method `{prop}`", self.a.show(&recv))));
            return Ty::Error;
        };
        // A method with type parameters of its own has no entry under the
        // name it was written as: one set of arguments is one member, and
        // which one this call reaches is what the call decides.
        let cname = cname.clone();
        if let Some(t) = self.tc_generic_method_call(c, &cname, &prop, hint) {
            return t;
        }
        let overload_key = self.overload_owner(&cname, &prop);
        let Some(sig) = self.a.classes.get(&cname).and_then(|ci| ci.methods.get(&prop)).cloned()
        else {
            if let Some(member) = crate::api::object_proto_method(&recv, &prop) {
                return self.tc_table_method(c, member, &recv, &prop);
            }
            // In JS units, a base-typed variable or array element (e.g.
            // `FilterEffect.filters[0].setSprite(v)` holding a `MaskFilter`) may
            // invoke a method defined only on a subclass; erase to `unknown` and
            // dispatch through `described_call`.
            if is_js {
                let sub: Option<(String, crate::ty::Ty)> = self
                    .a
                    .classes
                    .iter()
                    .find(|(sub, ci)| {
                        sub.as_str() != cname.as_str()
                            && self.a.descends(sub, &cname)
                            && ci.methods.contains_key(&prop)
                    })
                    .map(|(sub, ci)| (sub.clone(), ci.methods[&prop].call_result()));
                if let Some((sub, ret)) = sub {
                    let _ = self.compatible(&recv, &Ty::Unknown);
                    let _ = self.compatible(&Ty::Class(sub), &Ty::Unknown);
                    for arg in &c.arguments {
                        if let Some(e) = arg.as_expression() {
                            let t = self.tc_expr(e, None);
                            let _ = self.compatible(&t, &Ty::Unknown);
                        }
                    }
                    self.a.any_calls.insert((self.scope, c.node_id()));
                    return ret;
                }
            }
            self.check_overload_set(c, &prop, &overload_key, hint);
            self.err(m.span, format!("`{cname}` has no method `{prop}`"));
            return Ty::Error;
        };
        if self.probing && self.unsettled.contains(&sig.ll_name) {
            self.observe_args(&sig.ll_name, c);
            return PENDING;
        }
        let what = format!("`{cname}.{prop}`");
        // The overload the call matched answers, as a function's does:
        // `createElement("button")` is an `HTMLButtonElement` by its own
        // declaration and an `HTMLElement` by the implementation's, and
        // the implementation's is the one with a body to call. The
        // arguments are still checked against the implementation, which
        // is what compiles a callback among them: checking them against
        // the overload instead gave `node:test`'s sync callback the
        // async overload's shape and ran its hooks a tick late.
        let picked = self.matching_overload_set(c, &prop, &overload_key, hint);
        let dts_key = self.dts_generic_owner(&cname, &prop);
        let dts_narrow = self.matching_dts_generic(c, &dts_key, &sig, hint);
        let answered = self.tc_sig_call(c, &sig, &what);
        let own = Ty::Class(cname.clone());
        if self.a.methods_returning_this.contains(&sig.ll_name) && answered != own {
            self.record_narrow_result(c.node_id(), c.span, &answered, &own);
            return own;
        }
        if let Some(picked) = picked {
            let ret = self.inferred_call_result(&sig);
            let narrow = overload_result(&sig, &picked);
            if narrow != ret {
                self.record_narrow_result(c.node_id(), c.span, &ret, &narrow);
                return narrow;
            }
        }
        if let Some(narrow) = dts_narrow {
            let ret = self.inferred_call_result(&sig);
            if narrow != ret && !matches!(narrow, Ty::Error | Ty::Any | Ty::Unknown) {
                self.record_narrow_result(c.node_id(), c.span, &ret, &narrow);
                return narrow;
            }
        }
        answered
    }

    /// A method called through `!` or `as`, `c.m!(x)` or `(c.m as F)(x)`,
    /// which is `c.m(x)` once the types are gone: the receiver is `c`. A data
    /// member holding a function is a value, and the value call already reads
    /// what `!` and `as` assert about it, so only a method comes here.
    fn tc_asserted_method(&mut self, c: &'a CallExpression<'a>, hint: Option<&Ty>) -> Option<Ty> {
        if let Some((m, cast)) = asserted_keyed(&c.callee) {
            return self.tc_asserted_keyed(c, m, cast);
        }
        let (m, cast) = asserted_member(&c.callee)?;
        let quiet = std::mem::replace(&mut self.quiet, true);
        let recv = self.tc_expr(&m.object, None);
        self.quiet = quiet;
        let prop = m.property.name.as_str();
        let method = match recv.inner() {
            Ty::Class(cls) => self
                .a
                .classes
                .get(cls)
                .is_some_and(|ci| ci.methods.contains_key(prop) && ci.field(prop).is_none()),
            other => crate::infer::expr::native_method(other, prop),
        };
        if !method {
            return None;
        }
        self.a.asserted_methods.insert((self.scope, c.node_id()));
        let arity = cast.and_then(|t| match self.resolve(t) {
            Ty::Fn(f) if !f.rest => Some(f.params.len()),
            _ => None,
        });
        let prev = std::mem::replace(&mut self.cast_arity, arity);
        let t = self.tc_member_call(c, m, hint);
        self.cast_arity = prev;
        Some(t)
    }

    /// `c["m"]!(x)` or `(c[k] as F)(x)` where the key names a method of the
    /// class: the call `c[k](x)` is, with the receiver `c`.
    fn tc_asserted_keyed(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a ComputedMemberExpression<'a>,
        cast: Option<&'a TSType<'a>>,
    ) -> Option<Ty> {
        let name = self.key_name_of(&m.expression)?;
        let quiet = std::mem::replace(&mut self.quiet, true);
        let recv = self.tc_expr(&m.object, None);
        self.quiet = quiet;
        let Ty::Class(cls) = recv.inner() else { return None };
        if !self.a.classes.get(cls).is_some_and(|ci| ci.methods.contains_key(&name) && ci.field(&name).is_none()) {
            return None;
        }
        self.a.asserted_methods.insert((self.scope, c.node_id()));
        self.set_index_key(m.expression.node_id(), name.clone());
        let arity = cast.and_then(|t| match self.resolve(t) {
            Ty::Fn(f) if !f.rest => Some(f.params.len()),
            _ => None,
        });
        let prev = std::mem::replace(&mut self.cast_arity, arity);
        let t = self.tc_symbol_call(c, &m.object, &name, m.span);
        self.cast_arity = prev;
        Some(t)
    }

    /// `c.m.call(c, ...)` and `c.m.apply(c, [...])`, which name a method and
    /// its receiver together where the receiver is the object the method was
    /// read off.
    ///
    /// That is `c.m(...)` written differently, and it lowers to that call
    /// with no value made. Any other receiver is the general form over the
    /// method read as a value, which looks the method up on `c` and runs it
    /// on the receiver named: `d.get.call(c)` is `d`'s `get` over `c`, which a
    /// call `c.get()` is not. `apply` needs its arguments as a tuple, whose
    /// length is known here; an array goes the general way too.
    fn tc_call_apply(&mut self, c: &'a CallExpression<'a>) -> Option<Ty> {
        let Expression::StaticMemberExpression(outer) = &c.callee else { return None };
        let how = outer.property.name.as_str();
        if how != "call" && how != "apply" {
            return None;
        }
        let Expression::StaticMemberExpression(inner) = &outer.object else { return None };
        let first = c.arguments.first().and_then(|a| a.as_expression())?;
        if !same_receiver(&inner.object, first) {
            return None;
        }
        // Quietly first: a receiver that is not a class is not this form, and
        // the ordinary path types it again and reports what is wrong with it.
        let quiet = std::mem::replace(&mut self.quiet, true);
        let probe = self.tc_expr(&inner.object, None);
        self.quiet = quiet;
        let Ty::Class(cls) = probe.inner().clone() else { return None };
        let name = inner.property.name.as_str().to_string();
        let sig = self.a.classes.get(&cls)?.methods.get(&name)?.clone();
        let recv = self.tc_expr(&inner.object, None);
        let Some(first) = c.arguments.first().and_then(|a| a.as_expression()) else {
            self.err(
                c.span,
                format!("`{cls}.{name}.{how}` takes the receiver first"),
            );
            return Some(Ty::Never);
        };
        let got = self.tc_expr(first, Some(&recv));
        if !self.compatible(&got, &recv) {
            self.err(
                first.span(),
                format!(
                    "`{cls}.{name}.{how}` takes a `{cls}` as its receiver, and this is a {}",
                    self.a.show(&got)
                ),
            );
        }
        let rest: Vec<&'a Expression<'a>> =
            c.arguments[1..].iter().filter_map(|a| a.as_expression()).collect();
        if how == "call" {
            let n = rest.len();
            if n < sig.min_args || n > sig.params.len() {
                self.err(
                    c.span,
                    format!(
                        "`{cls}.{name}` takes {}..{} argument(s), got {n}",
                        sig.min_args,
                        sig.params.len()
                    ),
                );
            }
            for (e, want) in rest.iter().zip(&sig.params) {
                let t = self.tc_expr(e, Some(want));
                self.check_assign(e.span(), &t, want);
            }
            return Some(sig.ret);
        }
        // `apply`, whose one further argument is the argument list.
        let [list] = rest[..] else {
            self.err(
                c.span,
                format!("`{cls}.{name}.apply` takes the receiver and one argument list"),
            );
            return Some(Ty::Never);
        };
        let want = Ty::tuple(sig.params.clone());
        let got = self.tc_expr(list, Some(&want));
        let Ty::Tuple(items) = got.inner().clone() else {
            self.err(
                list.span(),
                format!(
                    "`{cls}.{name}.apply` needs its arguments as a tuple, whose length is \
                     known here; `{}` has none",
                    self.a.show(&got)
                ),
            );
            return Some(Ty::Never);
        };
        if items.len() < sig.min_args || items.len() > sig.params.len() {
            self.err(
                list.span(),
                format!(
                    "`{cls}.{name}` takes {}..{} argument(s), and this list has {}",
                    sig.min_args,
                    sig.params.len(),
                    items.len()
                ),
            );
        }
        for (t, want) in items.iter().zip(&sig.params) {
            if !self.compatible(t, want) {
                self.err(
                    list.span(),
                    format!(
                        "`{cls}.{name}` takes a `{}` where this list has a `{}`",
                        self.a.show(want),
                        self.a.show(t)
                    ),
                );
            }
        }
        Some(sig.ret)
    }

    /// `Array.from(source, map)`: what `[...source]` holds, or what the map
    /// answers for each of its elements and their index.
    pub(super) fn tc_array_from(&mut self, c: &'a CallExpression<'a>, hint: Option<&Ty>) -> Ty {
        let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) else {
            self.err(c.span, "`Array.from` needs an argument");
            return Ty::Error;
        };
        // Without a map the answer holds what the source does, so what the
        // position wants is what an array literal there is typed against.
        let source_hint = if c.arguments.len() < 2 { hint.filter(|h| matches!(h.inner(), Ty::Array(_))) } else { None };
        let t = self.tc_expr(e, source_hint);
        // `Array.from(xs, f)`, whose answer is what *`f`*
        // answers rather than what the source holds. The
        // second argument used to be read by neither half of
        // this compiler, so the map was silently dropped:
        // `Array.from([5, 6], (v, i) => v * 100 + i)` came
        // back `5,6`.
        if let Some(cb) = c.arguments.get(1).and_then(|a| a.as_expression()) {
            // The `{ length: n }` form has no values in it: node hands the
            // callback `undefined` and the index, which is what makes the
            // idiom a range rather than a map.
            let value = if matches!(t.inner(), Ty::Unknown) {
                if matches!(t, Ty::Any) { Ty::Any } else { Ty::Unknown }
            } else if let Ty::Tuple(parts) = t.inner() {
                if parts.is_empty() {
                    Ty::Never
                } else {
                    let mut up = super::UnionParts::default();
                    for p in parts.iter() {
                        self.collect_member(p.clone(), &mut up);
                    }
                    self.assemble_union(e.span(), up)
                }
            } else {
                self.sync_iterable_elem(&t).unwrap_or(Ty::Undef)
            };
            // What the map answers is the element the position
            // wants, where it says: `const bins: Bin[] =
            // Array.from({ length }, () => ({ data: [] }))`.
            let answer = match hint.map(Ty::inner) {
                Some(Ty::Array(x)) => (**x).clone(),
                _ => Ty::Never,
            };
            let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(
                vec![value, Ty::Num],
                answer,
            )));
            let got = self.tc_expr(cb, Some(&want));
            let Ty::Fn(f) = got.inner() else {
                self.err(
                    cb.span(),
                    format!(
                        "`Array.from`'s second argument is the map, and this \
                         is a `{}`",
                        self.a.show(&got)
                    ),
                );
                return Ty::Error;
            };
            if f.params.len() > 2 {
                self.err(cb.span(), "`Array.from`'s map takes a value and an index");
            }
            return Ty::Array(Arc::new(f.ret.clone()));
        }
        match t.inner() {
            Ty::Array(x) | Ty::Iter(x) | Ty::Set(x) | Ty::Gen(x, ..) => Ty::Array(Arc::clone(x)),
            Ty::Str => Ty::Array(Arc::new(Ty::Str)),
            // A typed array is an iterable of its element,
            // which for every width but the `BigInt64Array`
            // pair is a `number`.
            Ty::TypedArray(p) => Ty::Array(Arc::new(p.elem_ty())),
            // `Array.from({ length: n })`, which is node's
            // array-like form and the one a program writes to
            // make a row of a fixed size. What it holds is
            // whatever the element type turns out to be, which
            // the annotation on the left says; there is
            // nothing in the argument to read it from.
            Ty::Shape(i)
                if self.a.shapes[*i as usize].fields.len() == 1
                    && self.a.shapes[*i as usize].fields[0].name == "length" =>
            {
                let elem = match hint.map(Ty::inner) {
                    Some(Ty::Array(x)) => (**x).clone(),
                    _ => Ty::Num,
                };
                Ty::Array(Arc::new(elem))
            }
            // A source that never arrives, a branch the narrowing
            // ruled out, makes no array either.
            Ty::Never => Ty::Never,
            Ty::Unknown => Ty::Array(Arc::new(if matches!(t, Ty::Any) { Ty::Any } else { Ty::Unknown })),
            Ty::Tuple(parts) => {
                let elem = if parts.is_empty() {
                    match hint.map(Ty::inner) {
                        Some(Ty::Array(x)) => (**x).clone(),
                        _ => Ty::Never,
                    }
                } else {
                    let mut up = super::UnionParts::default();
                    for p in parts.iter() {
                        self.collect_member(p.clone(), &mut up);
                    }
                    self.assemble_union(e.span(), up)
                };
                Ty::Array(Arc::new(elem))
            }
            _ if let Some(elem) = self.sync_iterable_elem(&t) => Ty::Array(Arc::new(elem)),
            other => {
                self.err(e.span(), format!("`Array.from` cannot take a `{}`", self.a.show(other)));
                Ty::Error
            }
        }
    }

    /// `Array.prototype.slice.call(receiver, start?, end?)` (and `[].slice.call`).
    fn tc_array_prototype_slice_call(&mut self, c: &'a CallExpression<'a>, hint: Option<&Ty>) -> Ty {
        if c.arguments.is_empty() {
            self.err(c.span, "`Array.prototype.slice.call` needs a receiver argument");
            return Ty::Error;
        }
        if c.arguments.len() > 3 {
            self.err(
                c.span,
                format!(
                    "`Array.prototype.slice.call` expects 1..=3 argument(s), got {}",
                    c.arguments.len()
                ),
            );
            return Ty::Error;
        }
        let Some(recv_expr) = c.arguments[0].as_expression() else {
            self.err(
                c.arguments[0].span(),
                "spread arguments are not supported in `Array.prototype.slice.call`",
            );
            return Ty::Error;
        };
        let source_hint = hint.filter(|h| matches!(h.inner(), Ty::Array(_)));
        let recv_ty = self.tc_expr(recv_expr, source_hint);
        let opt_num = Ty::Num.opt();
        for arg in c.arguments.iter().skip(1) {
            let Some(e) = arg.as_expression() else {
                self.err(
                    arg.span(),
                    "spread arguments are not supported in `Array.prototype.slice.call`",
                );
                return Ty::Error;
            };
            let got = self.tc_expr(e, Some(&opt_num));
            self.check(e.span(), &got, &opt_num);
        }
        if matches!(recv_ty, Ty::Error) {
            return Ty::Error;
        }
        if recv_ty.is_opt() {
            self.err(
                recv_expr.span(),
                format!("`Array.prototype.slice.call` cannot take a `{}`", self.a.show(&recv_ty)),
            );
            return Ty::Error;
        }
        match recv_ty.inner() {
            Ty::Never => Ty::Never,
            Ty::Array(elem) => Ty::Array(Arc::clone(elem)),
            Ty::Arguments => Ty::Array(Arc::new(Ty::Any)),
            Ty::TemplateStrings | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                Ty::Array(Arc::new(Ty::Str))
            }
            Ty::TypedArray(p) => Ty::Array(Arc::new(p.elem_ty())),
            Ty::Unknown => Ty::Array(Arc::new(if matches!(recv_ty, Ty::Any) {
                Ty::Any
            } else {
                Ty::Unknown
            })),
            Ty::Tuple(parts) => {
                let elem = if parts.is_empty() {
                    match hint.map(Ty::inner) {
                        Some(Ty::Array(x)) => (**x).clone(),
                        _ => Ty::Never,
                    }
                } else {
                    let mut up = super::UnionParts::default();
                    for p in parts.iter() {
                        self.collect_member(p.clone(), &mut up);
                    }
                    self.assemble_union(recv_expr.span(), up)
                };
                Ty::Array(Arc::new(elem))
            }
            other => {
                self.err(
                    recv_expr.span(),
                    format!("`Array.prototype.slice.call` cannot take a `{}`", self.a.show(other)),
                );
                Ty::Error
            }
        }
    }

    /// The method of `Array.prototype.M.call(...)` (or `[].M.call(...)` for
    /// `"map"` and `"slice"`), where the callee is written so. Returns
    /// `Some((method, Some(array_id)))` for `Array.prototype.M.call` so callers
    /// can verify `Array` is not shadowed, and `Some((method, None))` for
    /// `[].M.call`.
    pub(crate) fn array_prototype_call<'x>(
        callee: &'x Expression<'a>,
    ) -> Option<(&'x str, Option<&'x IdentifierReference<'a>>)> {
        let Expression::StaticMemberExpression(call) = callee.without_parentheses() else {
            return None;
        };
        if call.property.name != "call" {
            return None;
        }
        let Expression::StaticMemberExpression(method) = call.object.without_parentheses() else {
            return None;
        };
        let name = method.property.name.as_str();
        match method.object.without_parentheses() {
            Expression::StaticMemberExpression(proto) if proto.property.name == "prototype" => {
                let Expression::Identifier(array) = proto.object.without_parentheses() else {
                    return None;
                };
                (array.name == "Array").then_some((name, Some(&**array)))
            }
            Expression::ArrayExpression(arr)
                if arr.elements.is_empty() && matches!(name, "map" | "slice") =>
            {
                Some((name, None))
            }
            _ => None,
        }
    }

    /// Whether `name` is the iteration member a value of this type answers
    /// itself from.
    pub(crate) fn iterates_itself(recv: &Ty, name: &str) -> bool {
        match recv.inner() {
            Ty::Gen(..) | Ty::Iter(_) => name == super::decl::ITERATOR,
            Ty::AsyncGen(_) => name == super::decl::ASYNC_ITERATOR,
            _ => false,
        }
    }

    /// The method a builtin's `[Symbol.iterator]()` is, which node defines
    /// as that same function: `Array.prototype[Symbol.iterator] ===
    /// Array.prototype.values`, and a `Map`'s is its `entries`.
    pub(crate) fn builtin_iteration_member(recv: &Ty, name: &str) -> Option<&'static str> {
        if name != super::decl::ITERATOR {
            return None;
        }
        match recv.inner() {
            Ty::Array(_) | Ty::Set(_) | Ty::Str => Some("values"),
            Ty::Map(..) => Some("entries"),
            _ => None,
        }
    }

    /// `x[Symbol.iterator]()`, as the member call it is.
    ///
    /// A class of the program's own answers one, and so do the builtins whose
    /// iteration member is one of their methods under another name. Any other
    /// builtin's iteration is the runtime's and has no member here to name,
    /// which is a refusal rather than a lookup that quietly finds nothing.
    fn tc_symbol_call(
        &mut self,
        c: &'a CallExpression<'a>,
        object: &'a Expression<'a>,
        name: &str,
        span: Span,
    ) -> Ty {
        let object = super::decl::iteration_receiver(object);
        let recv = self.tc_expr(object, None);
        if matches!(recv.inner(), Ty::Never) {
            return Ty::Never;
        }
        let shown = shown_key(name);
        // An iterator is its own iterable: the iteration member of a
        // generator, an async generator and a builtin iterator answers the
        // receiver, which is how a function taking `AsyncIterable<T>` steps
        // the generator it was handed.
        if Self::iterates_itself(&recv, name) {
            if !c.arguments.is_empty() {
                self.err(span, format!("`[{shown}]()` takes no arguments"));
            }
            return recv;
        }
        if Self::builtin_iteration_member(&recv, name).is_some()
            && let Some(elem) = self.iterable_elem(&recv)
        {
            if !c.arguments.is_empty() {
                self.err(span, format!("`[{shown}]()` takes no arguments"));
            }
            return Ty::Iter(Arc::new(elem));
        }
        if let Ty::Shape(idx) | Ty::Iface(idx) = recv.inner().clone() {
            if let Some((_, field)) = self.a.shapes[idx as usize].field(name) {
                let fty = field.ty.clone();
                if let Ty::Fn(sig) = fty.inner() {
                    let what = format!("`{}[{shown}]`", self.a.show(recv.inner()));
                    self.tc_call_args_rest(c, &sig.params, sig.min_args, sig.rest, &what);
                    return sig.ret.clone();
                }
            }
            self.err(
                span,
                format!("`{}` has no `[{shown}]` to call", self.a.show(recv.inner())),
            );
            return Ty::Error;
        }
        let Ty::Class(cls) = recv.inner().clone() else {
            self.err(
                span,
                format!("`{}` has no `[{shown}]` to call", self.a.show(recv.inner())),
            );
            return Ty::Error;
        };
        let Some(sig) = self.a.classes.get(&cls).and_then(|ci| ci.methods.get(name)).cloned() else {
            self.err(span, format!("`{cls}` has no `[{shown}]`"));
            return Ty::Error;
        };
        let what = format!("`{cls}[{shown}]`");
        let out = self.inferred_call_result(&sig);
        self.tc_call_args_min(c, &sig.params, sig.min_args, out, &what)
    }

    /// `raw[key]()` with `key: "json" | "text"`: a method under each name
    /// the key may hold, each typed as the call it is, and the answer
    /// whichever ran. Only where every name is a method of the receiver's
    /// surface, a class's or the table's, so a key that may name a field
    /// keeps the ordinary path.
    fn tc_keyed_method_call(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a ComputedMemberExpression<'a>,
    ) -> Option<Ty> {
        if self.module_of(&m.object).is_some() || self.class_value(&m.object).is_some() {
            return None;
        }
        let quiet = std::mem::replace(&mut self.quiet, true);
        let names = self.literal_key_names(&m.expression);
        let recv = self.tc_expr(&m.object, None);
        self.quiet = quiet;
        let names = names?;
        let recv = recv.inner().widen_lits();
        if names.len() == 1 && matches!(recv, Ty::Class(_)) {
            return None;
        }
        let method = |inf: &Self, name: &str| match &recv {
            Ty::Class(cls) => inf.a.classes.get(cls).is_some_and(|ci| {
                (ci.methods.contains_key(name)
                    || inf.generic_methods.contains_key(&(cls.clone(), name.to_string())))
                    && ci.field(name).is_none()
            }),
            _ => crate::api::method(&recv, name).is_some(),
        };
        if !names.iter().all(|n| method(self, n)) {
            return None;
        }
        self.tc_expr(&m.object, None);
        let mut results = Vec::new();
        let mut parts = UnionParts::default();
        for name in &names {
            let mut member = name.clone();
            let t = match &recv {
                // A method with type parameters of its own is one member per
                // set of arguments, and `call_target` holds one per call, so
                // the member this name reaches is kept beside it instead.
                Ty::Class(cls) if !self.a.classes[cls].methods.contains_key(name) => {
                    let t = self.tc_generic_method_call(c, cls, name, None).unwrap_or(Ty::Error);
                    if let Some(target) = self.a.call_target.remove(&(self.scope, c.node_id())) {
                        member = target;
                    }
                    t
                }
                Ty::Class(cls) => {
                    let sig = self.a.classes[cls].methods[name].clone();
                    let what = format!("`{cls}[{}]`", shown_key(name));
                    let out = self.inferred_call_result(&sig);
                    self.tc_call_args_min(c, &sig.params, sig.min_args, out, &what)
                }
                _ => {
                    let member = crate::api::method(&recv, name).expect("checked above");
                    self.tc_table_method(c, member, &recv, name)
                }
            };
            // A member whose answer is not known yet, an instance whose body
            // is still to be read, makes the whole call one: a union holding
            // the refusal would be reported as a mismatch rather than read
            // again.
            if t.refused() {
                return Some(Ty::Error);
            }
            results.push((name.clone(), member, t.clone()));
            self.collect_member(t, &mut parts);
        }
        if let [name] = names.as_slice() {
            if self.scope != 0 {
                self.a.scoped_key_names.insert((self.scope, m.expression.node_id()), name.clone());
            } else {
                self.a.key_names.insert(m.expression.node_id(), name.clone());
            }
            return results.pop().map(|(_, _, t)| t);
        }
        let out = self.assemble_union(c.span, parts);
        // Each answer is read into the union, which for a promise is the view
        // that converts what it settles with.
        for (_, _, t) in &results {
            self.compatible(t, &out);
        }
        self.record_index_key(m.expression.node_id(), IndexKey::Set(names));
        self.a.keyed_calls.insert((self.scope, c.node_id()), results);
        Some(out)
    }

    /// `body.then(f)` on what `tsc` types as `any`, which is a method of
    /// whatever the box holds: each type the program boxes that has the
    /// method is a call of its own, typed as the call it is, and the builder
    /// makes the one the box's id names. Nothing is looked up at run time;
    /// the closed world already knows every type a box can hold.
    fn tc_described_call(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
        prop: &str,
        is_any: bool,
    ) -> Option<Ty> {
        struct SigCacheEntry {
            params: Vec<Option<Ty>>,
            fits: bool,
            callbacks: Vec<Option<Ty>>,
        }
        struct SpreadSigCacheEntry {
            params: Vec<Ty>,
            min_args: usize,
            rest: bool,
            fits: bool,
            callbacks: Vec<Option<Ty>>,
        }
        // During `infer_params` probing, `any.m(...)` always resolves to `Ty::Any`
        // and all `described_calls` recorded before Pass A are discarded. Type
        // each argument expression once so nested calls still run `observe_args`.
        if self.probing && is_any {
            for arg in &c.arguments {
                match arg {
                    Argument::SpreadElement(s) => {
                        let _ = self.tc_expr(&s.argument, None);
                    }
                    _ => {
                        if let Some(e) = arg.as_expression() {
                            let _ = self.tc_expr(e, None);
                        }
                    }
                }
            }
            return Some(Ty::Any);
        }
        let reaction = matches!(prop, "then" | "catch");
        let mut holders: Vec<Ty> = {
            let index = self.ensure_described_index();
            let class_holders = if is_any {
                index.any_class_methods.get(prop)
            } else {
                index.exact_class_methods.get(prop)
            };
            let mut out: Vec<Ty> = class_holders.cloned().unwrap_or_default();
            for t in &index.non_class_described {
                let has = match t {
                    Ty::Promise(_) => reaction,
                    Ty::Gen(..) | Ty::AsyncGen(_) => matches!(prop, "next" | "return" | "throw"),
                    Ty::Iter(_) => prop == "next" || crate::api::method(t, prop).is_some(),
                    _ => crate::api::method(t, prop).is_some(),
                };
                if has {
                    out.push(t.clone());
                }
            }
            out
        };
        if is_any {
            // Include `Promise` types boxed earlier in the current round (e.g.
            // returned by an inner `any.m()` call in a chained `a.m().then(...)`)
            // which will be in `a.described` by the time `build` runs.
            if reaction {
                for t in self.boxed.borrow().iter() {
                    if matches!(t, Ty::Promise(_)) && !holders.contains(t) {
                        holders.push(t.clone());
                    }
                }
            }
            // Arrays and strings are direct tags in `unknown` rather than described
            // boxes; include them when `any.m(...)` names a method on them (e.g.
            // `any.push(x)`, `any.slice(1)`).
            let arr_any = Ty::Array(Arc::new(Ty::Unknown));
            if crate::api::method(&arr_any, prop).is_some() && !holders.contains(&arr_any) {
                holders.push(arr_any);
            }
            if crate::api::method(&Ty::Str, prop).is_some() && !holders.contains(&Ty::Str) {
                holders.push(Ty::Str);
            }
        }
        if holders.is_empty() {
            return None;
        }
        let mut results = Vec::new();
        let mut parts = UnionParts::default();
        // A holder the arguments do not fit is a box the call stops on, as
        // an argument whose tag disagrees with its parameter stops: node
        // would hand the callback a value its body was not compiled for.
        //
        // A callback is built once, so one whose parameters take their types
        // from the holder has to take the same ones from each. One whose
        // parameters are all written has one body whatever the holder, and
        // the adapter carries it into each holder's slot.
        let contextual = |params: &FormalParameters<'a>| {
            params.items.iter().any(|p| p.type_annotation.is_none()) || params.rest.is_some()
        };
        let callbacks: Vec<NodeId> = c.arguments.iter()
            .filter_map(|a| a.as_expression())
            .filter(|e| match e.without_parentheses() {
                Expression::ArrowFunctionExpression(f) => contextual(&f.params),
                Expression::FunctionExpression(f) => contextual(&f.params),
                _ => false,
            })
            .map(|e| e.without_parentheses().node_id())
            .collect();
        let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
        let has_spread = c.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_)));
        let n_args = c.arguments.len();
        let cur_cast_arity = if is_js && is_any { Some(n_args) } else { self.cast_arity };
        let mut fitting = None;
        let mut refused = None;
        let mut forced_any = false;
        let mut last_typed_was_fitting = false;
        'scan: for attempt in 0..2 {
            results.clear();
            parts = UnionParts::default();
            fitting = None;
            refused = None;
            last_typed_was_fitting = false;
            let mut typed_as: Option<Vec<Option<Ty>>> = None;
            // Cache `(effective arg types -> (fits, callbacks_now))` for `Ty::Class`
            // holders within this attempt so subclasses inheriting the same method
            // signature do not re-type the call's arguments redundantly.
            let mut sig_cache: Vec<SigCacheEntry> = Vec::new();
            let mut spread_sig_cache: Vec<SpreadSigCacheEntry> = Vec::new();
            if attempt == 1 {
                forced_any = true;
                for n in &callbacks {
                    self.any_callback_nodes.insert(*n);
                }
            }
            for holder in &holders {
                // The list is the last reading's, so a type it names may be one
                // this reading has not reached yet, and a call cannot be typed
                // against it: a box of it stops, as one the arguments do not fit.
                let (shapes, sums, unions) = (self.a.shapes.len() as u32, self.a.sums.len() as u32, self.a.unions.len() as u32);
                let reached = !holder.any_part(&mut |t| match t {
                    Ty::Shape(i) | Ty::Iface(i) => *i >= shapes,
                    Ty::Sum(i) | Ty::FormData(i) => *i >= sums,
                    Ty::Union(i) => *i >= unions,
                    _ => false,
                });
                if !reached {
                    results.push((holder.clone(), None));
                    continue;
                }
                let (fits, t_opt, callbacks_now) = if let Ty::Class(cls) = holder {
                    let sig = self.a.classes[cls].methods[prop].clone();
                    let at = ArgumentTypes { params: &sig.params, min_args: sig.min_args, rest: sig.rest };
                    if !has_spread {
                        let class_cast_arity = if is_any && at.maximum_count().is_some_and(|max| max > 0 && n_args > max) {
                            Some(n_args)
                        } else {
                            cur_cast_arity
                        };
                        let arity_ok = n_args >= at.required_count()
                            && at.maximum_count().is_none_or(|max| {
                                n_args <= max || class_cast_arity.is_some_and(|cast| n_args <= cast)
                            });
                        if !arity_ok {
                            (false, None, Vec::new())
                        } else if n_args == 0 {
                            let t = self.inferred_call_result(&sig);
                            (true, Some(t), Vec::new())
                        } else if let Some(hit) = sig_cache.iter().find(|e| {
                            e.params.len() == n_args
                                && e.params.iter().enumerate().all(|(i, p)| p.as_ref() == at.argument_type(i))
                        }) {
                            let cached_fits = hit.fits;
                            let cached_cbs = hit.callbacks.clone();
                            let t = if cached_fits { Some(self.inferred_call_result(&sig)) } else { None };
                            (cached_fits, t, cached_cbs)
                        } else {
                            let quiet = std::mem::replace(&mut self.quiet, true);
                            let prev_arity = self.cast_arity;
                            self.cast_arity = class_cast_arity;
                            let before = self.quiet_errors;
                            let what = format!("`{cls}.{prop}`");
                            let t = self.tc_sig_call(c, &sig, &what);
                            let fits = self.quiet_errors == before;
                            self.cast_arity = prev_arity;
                            self.quiet = quiet;
                            let cbs: Vec<Option<Ty>> = if fits {
                                callbacks.iter().map(|n| self.ty_at_opt(*n)).collect()
                            } else {
                                Vec::new()
                            };
                            let eff: Vec<Option<Ty>> = (0..n_args).map(|i| at.argument_type(i).cloned()).collect();
                            sig_cache.push(SigCacheEntry { params: eff, fits, callbacks: cbs.clone() });
                            last_typed_was_fitting = fits && fitting.is_none();
                            (fits, fits.then_some(t), cbs)
                        }
                    } else if let Some(hit) = spread_sig_cache.iter().find(|e| {
                        e.min_args == sig.min_args
                            && e.rest == sig.rest
                            && e.params.as_slice() == sig.params.as_slice()
                    }) {
                        let cached_fits = hit.fits;
                        let cached_cbs = hit.callbacks.clone();
                        let t = if cached_fits { Some(self.inferred_call_result(&sig)) } else { None };
                        (cached_fits, t, cached_cbs)
                    } else {
                        let quiet = std::mem::replace(&mut self.quiet, true);
                        let prev_arity = self.cast_arity;
                        self.cast_arity = cur_cast_arity;
                        let before = self.quiet_errors;
                        let what = format!("`{cls}.{prop}`");
                        let t = self.tc_sig_call(c, &sig, &what);
                        let fits = self.quiet_errors == before;
                        self.cast_arity = prev_arity;
                        self.quiet = quiet;
                        let cbs: Vec<Option<Ty>> = if fits {
                            callbacks.iter().map(|n| self.ty_at_opt(*n)).collect()
                        } else {
                            Vec::new()
                        };
                        spread_sig_cache.push(SpreadSigCacheEntry {
                            params: sig.params.clone(),
                            min_args: sig.min_args,
                            rest: sig.rest,
                            fits,
                            callbacks: cbs.clone(),
                        });
                        last_typed_was_fitting = fits && fitting.is_none();
                        (fits, fits.then_some(t), cbs)
                    }
                } else {
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    let prev_arity = self.cast_arity;
                    self.cast_arity = cur_cast_arity;
                    let before = self.quiet_errors;
                    let t = self.tc_described_arm(c, m, prop, holder);
                    let fits = self.quiet_errors == before;
                    self.cast_arity = prev_arity;
                    self.quiet = quiet;
                    let cbs: Vec<Option<Ty>> = if fits {
                        callbacks.iter().map(|n| self.ty_at_opt(*n)).collect()
                    } else {
                        Vec::new()
                    };
                    last_typed_was_fitting = fits && fitting.is_none();
                    (fits, fits.then_some(t), cbs)
                };
                if !fits {
                    refused.get_or_insert_with(|| holder.clone());
                    results.push((holder.clone(), None));
                    continue;
                }
                let t = t_opt.expect("fitting arm has return type");
                match &typed_as {
                    Some(first) if *first != callbacks_now => {
                        if attempt == 0 && is_js && !callbacks.is_empty() {
                            continue 'scan;
                        }
                        if forced_any {
                            for n in &callbacks {
                                self.any_callback_nodes.remove(n);
                            }
                        }
                        self.err(
                            c.span,
                            format!(
                                "`{prop}` is called on what `tsc` types as `any`, and its callback is typed \
                                 differently for each type the value may hold; annotate the callback's parameters"
                            ),
                        );
                        return Some(Ty::Error);
                    }
                    Some(_) => {}
                    None => typed_as = Some(callbacks_now),
                }
                fitting.get_or_insert_with(|| holder.clone());
                self.collect_member(t.clone(), &mut parts);
                results.push((holder.clone(), Some(t)));
            }
            break;
        }
        // None fits: for `any`, fall back to dynamic property-call dispatch
        // (e.g. a record holding a custom callback); otherwise report the first refusal.
        let Some(fitting) = fitting else {
            if forced_any {
                for n in &callbacks {
                    self.any_callback_nodes.remove(n);
                }
            }
            if is_any {
                self.box_described_method(prop);
                return None;
            }
            let holder = refused?;
            return Some(self.tc_described_arm(c, m, prop, &holder));
        };
        // Typed once more under a holder that fits, so what the arguments'
        // nodes hold is a typing the builder can build.
        if !(c.arguments.is_empty() && matches!(fitting, Ty::Class(_)))
            && !(self.quiet && last_typed_was_fitting)
        {
            let prev_arity = self.cast_arity;
            self.cast_arity = if is_any
                && matches!(fitting, Ty::Class(_))
                && cur_cast_arity.is_none()
            {
                Some(n_args)
            } else {
                cur_cast_arity
            };
            self.tc_described_arm(c, m, prop, &fitting);
            self.cast_arity = prev_arity;
        }
        if forced_any {
            for n in &callbacks {
                self.any_callback_nodes.remove(n);
            }
        }
        if is_any {
            for arg in &c.arguments {
                if let Some(e) = arg.as_expression()
                    && let Some(at) = self.ty_at_opt(e.node_id())
                {
                    let _ = self.compatible(&at, &Ty::Unknown);
                }
            }
            for (_, t) in results.iter().filter_map(|(h, t)| Some((h, t.as_ref()?))) {
                let _ = self.compatible(t, &Ty::Unknown);
            }
            self.a.described_calls.insert((self.scope, c.node_id()), results);
            return Some(Ty::Any);
        }
        let out = self.assemble_union(c.span, parts);
        for (_, t) in results.iter().filter_map(|(h, t)| Some((h, t.as_ref()?))) {
            self.compatible(t, &out);
        }
        self.a.described_calls.insert((self.scope, c.node_id()), results);
        Some(out)
    }

    fn tc_described_arm(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
        prop: &str,
        holder: &Ty,
    ) -> Ty {
        match holder {
            Ty::Class(cls) => {
                let sig = self.a.classes[cls].methods[prop].clone();
                let what = format!("`{cls}.{prop}`");
                self.tc_sig_call(c, &sig, &what)
            }
            Ty::Promise(value) => {
                let value = (**value).clone();
                self.promise_reaction_ty(c, m, prop, &value, None)
            }
            _ => {
                if let Some(t) = self.tc_iter_or_gen_method(c, m, prop, holder) {
                    return t;
                }
                if let Some(t) = self.tc_regex_call(holder, prop, c, c.span) {
                    return t;
                }
                let member = crate::api::method(holder, prop).expect("a holder has the method");
                self.tc_table_method(c, member, holder, prop)
            }
        }
    }

    fn tc_iter_or_gen_method(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
        prop: &str,
        recv: &Ty,
    ) -> Option<Ty> {
        if let Ty::Gen(t, r, _) = recv
            && (prop == "return" || prop == "throw")
        {
            let end = r.generator_end();
            if let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) {
                if prop == "return" {
                    let got = self.tc_expr(arg, Some(&end));
                    self.check_assign(arg.span(), &got, &end);
                } else {
                    self.tc_expr(arg, None);
                }
            }
            return Some(self.native_step_type(t, end));
        }
        if let Ty::AsyncGen(t) = recv
            && (prop == "return" || prop == "throw")
        {
            if let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) {
                let got = self.tc_expr(arg, None);
                if prop == "return" && !matches!(got.inner(), Ty::Undef | Ty::Void) {
                    self.err(
                        arg.span(),
                        "`return` with a value is not supported on an async generator: nothing here carries what its body returns",
                    );
                }
            }
            return Some(Ty::Promise(Arc::new(self.native_step_type(t, Ty::Undef))));
        }
        if let Ty::AsyncGen(t) | Ty::Gen(t, ..) | Ty::Iter(t) = recv
            && prop == "next"
        {
            if matches!(recv, Ty::AsyncGen(_)) && !c.arguments.is_empty() {
                self.err(
                    m.span,
                    "`next` with an argument is not supported on an async generator: nothing here reads what its `yield` is sent",
                );
            }
            let returned = match recv {
                Ty::Gen(_, r, n) => {
                    let n = (**n).clone();
                    if let Some(arg) = c.arguments.first().and_then(|a| a.as_expression()) {
                        let got = self.tc_expr(arg, Some(&n));
                        self.check_assign(arg.span(), &got, &n);
                    }
                    r.generator_end()
                }
                _ => Ty::Undef,
            };
            let step = self.native_step_type(t, returned);
            return Some(if matches!(recv, Ty::AsyncGen(_)) {
                Ty::Promise(Arc::new(step))
            } else {
                step
            });
        }
        None
    }

    fn tc_array_ctor(
        &mut self,
        span: Span,
        type_args: Option<&'a TSTypeParameterInstantiation<'a>>,
        arguments: &'a [Argument<'a>],
        hint: Option<&Ty>,
    ) -> Ty {
        let elem = match type_args {
            Some(a) if !a.params.is_empty() => self.resolve(&a.params[0]),
            _ => match hint.map(Ty::inner) {
                Some(Ty::Array(t)) => (**t).clone(),
                Some(Ty::ArrayMin(arr, _)) => match arr.inner() {
                    Ty::Array(t) => (**t).clone(),
                    _ => Ty::Any,
                },
                Some(Ty::OpenTuple(o)) => match o.array.inner() {
                    Ty::Array(t) => (**t).clone(),
                    _ => Ty::Any,
                },
                Some(Ty::Tuple(items)) if !items.is_empty() => {
                    let first = items[0].clone();
                    if items.iter().all(|it| *it == first) {
                        first
                    } else {
                        let mut parts = UnionParts::default();
                        for it in items.iter() {
                            self.collect_member(it.clone(), &mut parts);
                        }
                        self.assemble_union(span, parts)
                    }
                }
                _ => match self.filled_with(super::fill::Empty::Array) {
                    Some(Ty::Array(t)) => Arc::unwrap_or_clone(t),
                    _ => Ty::Any,
                },
            },
        };
        if let Some(e) = arguments.first().and_then(|a| a.as_expression()) {
            let got = self.tc_expr(e, Some(&Ty::Num));
            let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
            if got.inner() != &Ty::Num
                && !(is_js && matches!(got.peel_opt(), Ty::Any | Ty::Unknown))
            {
                self.err(
                    e.span(),
                    format!("`new Array` takes a length; this is a {}", self.a.show(&got)),
                );
            }
        }
        // `new Array(1, 2, 3)` is JavaScript's other meaning for the same
        // syntax, and one an array literal already spells without the
        // ambiguity that made it a footgute.
        if arguments.len() > 1 {
            self.err(
                span,
                "`new Array` here takes a length and nothing else; \
                 `[a, b, c]` is how an array of those elements is written",
            );
        }
        Ty::Array(Arc::new(elem))
    }

    /// The declared return type of an identity generic call instantiated with
    /// explicit type arguments, e.g. `Struct_.lambda<XLambda>(...)`.
    fn identity_call_return_ty(
        &mut self,
        c: &'a CallExpression<'a>,
        targs: &'a TSTypeParameterInstantiation<'a>,
    ) -> Option<Ty> {
        let file = self.file as usize;
        let g = match c.callee.without_parentheses() {
            Expression::Identifier(id) => self.generic_fns[file].get(id.name.as_str()).cloned(),
            Expression::StaticMemberExpression(m) => match self.module_of(&m.object) {
                Some(Dep::File(home)) => self.exports[home as usize]
                    .get(m.property.name.as_str())
                    .and_then(|e| e.generic_fn.clone()),
                _ => None,
            },
            _ => None,
        }?;
        let ret_ann = g
            .decl
            .return_type()
            .or_else(|| g.decl.params().items.first().and_then(|p| p.type_annotation.as_deref()))?;
        let quiet = std::mem::replace(&mut self.quiet, true);
        let mut bindings: HashMap<String, Ty> = HashMap::default();
        for (p, w) in g.params.iter().zip(targs.params.iter()) {
            bindings.insert(p.name.clone(), self.resolve(w));
        }
        let save = self.file;
        self.file = g.file;
        self.type_params.push(bindings);
        for p in &g.params {
            if !self.type_params.last().is_some_and(|m| m.contains_key(&p.name))
                && let Some(def) = p.default
            {
                let t = self.resolve(def);
                if let Some(m) = self.type_params.last_mut() {
                    m.insert(p.name.clone(), t);
                }
            }
        }
        let ret_ty = self.resolve(&ret_ann.type_annotation);
        self.type_params.pop();
        self.file = save;
        self.quiet = quiet;
        Some(ret_ty)
    }

    pub(super) fn tc_call(&mut self, c: &'a CallExpression<'a>, hint: Option<&Ty>) -> Ty {
        self.call_predicates.remove(&(self.scope, c.node_id()));
        self.note_guarded_argument(c);
        // A call to an identity is its argument: `Analysis::identity_calls`.
        if let Some(arg) = self.identity_call(c) {
            self.a.identity_calls.insert((self.scope, c.node_id()));
            if let Some(targs) = c.type_arguments.as_deref()
                && let Some(ret_ty) = self.identity_call_return_ty(c, targs)
                && let Ty::Fn(want_fn) = ret_ty.inner()
                && let Some(props) = want_fn.properties
            {
                return match self.tc_expr(arg, hint.or(Some(&ret_ty))) {
                    Ty::Fn(mut got_fn) if got_fn.properties.is_none() => {
                        Arc::make_mut(&mut got_fn).properties = Some(props);
                        Ty::Fn(got_fn)
                    }
                    got => got,
                };
            }
            return self.tc_expr(arg, hint);
        }
        // `Array.prototype.map.call(bytes, f)`, the method lent to a value that
        // is not an array: node makes a new array of what `f` answers for each
        // element in order, which is `Array.from(bytes, f)` with the same two
        // arguments. A callback that takes the receiver third is handed the
        // value itself there, which no copy is.
        //
        // `Array.prototype.slice.call(recv, start?, end?)` (and `[].slice.call`):
        // slices an array, `arguments`, tuple, string, typed array, or unknown
        // value into a plain array.
        if let Some((method, array)) = Self::array_prototype_call(&c.callee)
            && array.is_none_or(|id| self.sym_of(id).is_none())
        {
            match method {
                "map" => {
                    if let Some(cb) = c.arguments.get(1).and_then(|a| a.as_expression())
                        && match cb.without_parentheses() {
                            Expression::ArrowFunctionExpression(f) => f.params.items.len() > 2 || f.params.rest.is_some(),
                            Expression::FunctionExpression(f) => f.params.items.len() > 2 || f.params.rest.is_some(),
                            _ => false,
                        }
                    {
                        self.err(cb.span(), "`Array.prototype.map.call` hands its callback the value it was lent to as the third argument, which is not built; read it from the outer binding instead");
                        return Ty::Error;
                    }
                    self.a.array_prototype_maps.insert((self.scope, c.node_id()));
                    return self.tc_array_from(c, hint);
                }
                "slice" => return self.tc_array_prototype_slice_call(c, hint),
                _ => {
                    self.err(c.span, format!("`Array.prototype.{method}.call` is not built; `Array.from` and the method are"));
                    return Ty::Error;
                }
            }
        }
        if let Some((generic, public)) = self.generic_alias(&c.callee) {
            if let Some(symbol) = self.value_symbol(&c.callee) { self.a.captured.insert(symbol); }
            if self.cur_fn.is_none()
                && let Some(symbol) = self.value_symbol(&c.callee)
                && let Some(initializer) = self.const_initializers.get(&symbol)
                && initializer.file == self.file && c.span.start < initializer.expression.span().start
            {
                self.err(c.span, "this binding is used before its declaration");
            }
            let exposed = public.map(|_| self.tc_value_call(c, hint));
            let result = self.tc_generic_call(c, &generic, hint);
            self.a.static_alias_calls.insert((self.scope, c.node_id()));
            return exposed.unwrap_or(result);
        }
        // `Object.defineProperty(X.prototype, "m", { get() { ... } })`, which
        // is the definition site of a computed property the program declared.
        // It emits nothing and its descriptor is read where the extensions are
        // collected, so neither the target nor the getter is typed as an
        // argument here: `X.prototype` is not a value.
        if self.is_ext_define(c) {
            return Ty::Void;
        }
        // `Object.defineProperty(x, k, { value })` on an instance, which
        // stores the field the class declared for `k`: the constructor's
        // pre-scan declared it where the call is on `this`, and a class
        // declares the rest. The descriptor's flags were read there.
        if let Some(t) = self.tc_define_own(c) {
            return t;
        }
        // `this.#m(...)`. A private member is reachable only from inside the
        // class that declares it, so the call is exact and needs none of the
        // dispatch below.
        if let Expression::PrivateFieldExpression(pf) = &c.callee {
            let recv = self.tc_expr(&pf.object, None);
            let name = format!("#{}", pf.field.name);
            let Ty::Class(cls) = recv.inner().clone() else {
                self.err(pf.span, format!("`{name}` is only on a class"));
                return Ty::Error;
            };
            if let Some(t) = self.tc_generic_method_call(c, &cls, &name, hint) {
                return t;
            }
            // `this.#handler(c)` where `#handler` is a field holding a
            // function: the field is read and called as any closure is.
            let Some(sig) = self.a.classes.get(&cls).and_then(|ci| ci.methods.get(&name)).cloned()
            else {
                return self.tc_value_call(c, hint);
            };
            let what = format!("`{cls}.{name}`");
            if c.arguments.len() < sig.min_args || c.arguments.len() > sig.params.len() {
                self.err(
                    c.span,
                    format!("{what} takes {}..{} argument(s)", sig.min_args, sig.params.len()),
                );
            }
            // What a call answers, which for an `async` method is the promise
            // of what its body returns rather than that value: read as the
            // body's, `return this.#open()` handed the caller the promise
            // itself as the value it settled with.
            let out = self.inferred_call_result(&sig);
            return self.tc_call_args_min(c, &sig.params, sig.min_args, out, &what);
        }
        // `x[Symbol.iterator]()`, which is the same member `*[Symbol.iterator]()`
        // declares, written the way the specification writes it. A symbol is
        // not a value here, so the index is read rather than typed and what is
        // left is the method call it already was.
        if let Expression::ComputedMemberExpression(m) = &c.callee
            && let Expression::StaticMemberExpression(k) = &m.expression
            && let Some(name) = crate::infer::well_known_symbol(k)
        {
            return self.tc_symbol_call(c, &m.object, name, m.span);
        }
        // `proc[on ? "on" : "off"](signal, f)`: a call of whichever of a
        // builtin module's functions the key names, each typed as the call
        // it is, which the builder makes by comparing the key.
        if let Expression::ComputedMemberExpression(m) = &c.callee
            && let Some(dep @ Dep::Builtin(_)) = self.module_of(&m.object)
            && let Some(names) = self.literal_key_names(&m.expression)
            && names.len() > 1
        {
            self.record_index_key(m.expression.node_id(), IndexKey::Set(names.clone()));
            let mut parts = super::UnionParts::default();
            for name in names {
                let t = self.tc_module_call(dep, &name, c, m.span, hint);
                self.collect_member(t, &mut parts);
            }
            return self.assemble_union(c.span, parts);
        }
        if let Expression::ComputedMemberExpression(m) = &c.callee
            && let Some(t) = self.tc_keyed_method_call(c, m)
        {
            return t;
        }
        // `any[k](args)` computed method call: typecheck receiver, key, and args
        // dynamically; lowered by closed-world class/closure dispatch in build.
        if let Expression::ComputedMemberExpression(m) = &c.callee {
            let mark = self.error_mark();
            let obj_ty = self.tc_expr(&m.object, None);
            if self.is_any_node(m.object.node_id(), &obj_ty) {
                let k = self.tc_expr(&m.expression, None);
                let _ = self.compatible(&k, &Ty::Unknown);
                for arg in &c.arguments {
                    if let Some(e) = arg.as_expression() {
                        let t = self.tc_expr(e, None);
                        let _ = self.compatible(&t, &Ty::Unknown);
                    }
                }
                self.a.any_calls.insert((self.scope, c.node_id()));
                return Ty::Any;
            }
            self.rollback_errors(mark);
        }
        // `o[k](...)` where `k` is a name the program wrote, which is the same
        // member `[k]() { ... }` declares. The index is read rather than
        // typed, exactly as the well-known one above is, and what is left is
        // the method call it already was. Only where the receiver has such a
        // member, so an ordinary index into a record keeps the path it had.
        if let Expression::ComputedMemberExpression(m) = &c.callee
            && let Some(name) = self.key_name_of(&m.expression)
        {
            // A static under the same spelling, `C[k](...)`, which is the
            // class's own name rather than a receiver's.
            if let Some(cls) = self.class_value(&m.object)
                && let Some(sg) = self.a.static_method(&cls, &name)
            {
                let what = format!("`{cls}[{}]`", shown_key(&name));
                let out = self.inferred_call_result(&sg);
                return self.tc_call_args_min(c, &sg.params, sg.min_args, out, &what);
            }
            let quiet = std::mem::replace(&mut self.quiet, true);
            let recv = self.tc_expr(&m.object, None);
            self.quiet = quiet;
            if let Ty::Class(cls) = recv.inner()
                && self.a.classes.get(cls).is_some_and(|ci| ci.methods.contains_key(&name))
            {
                return self.tc_symbol_call(c, &m.object, &name, m.span);
            }
            // A layout holding the member in a slot, which is `o.m(...)`
            // under the name the key spells: a closure the field holds,
            // called through it.
            if let Some((ft, declared_opt)) = self.callable_field(recv.inner(), &name) {
                self.tc_expr(&m.object, None);
                if ft.construct && !ft.callable_constructor {
                    self.err(c.span, "a constructor must be invoked with `new`");
                    return Ty::Error;
                }
                let what = format!("`[{}]`", shown_key(&name));
                self.tc_call_args_rest(c, &ft.params, ft.min_args, ft.rest, &what);
                if declared_opt
                    && !c.optional
                    && !self.graph.unit(self.file).program.source_type.is_javascript()
                {
                    self.err(c.span, format!("{what} may be undefined; call it with `?.()`"));
                }
                let out = ft.ret.clone();
                return if c.optional && declared_opt { out.opt() } else { out };
            }
        }
        if matches!(&c.callee, Expression::Super(_)) {
            // `super(...)` runs the base constructor on the same object.
            let Some(FnKey::Ctor(cls)) = self.cur_fn.clone() else {
                self.err(c.span, "`super()` is only valid in a constructor");
                return Ty::Void;
            };
            let base = self.a.classes.get(&cls).and_then(|ci| ci.base.clone());
            let Some(base) = base else {
                // The runtime value this class extends, made by what `new`
                // of it takes.
                if let Some(native) = self.a.classes.get(&cls).and_then(|ci| ci.native.clone()) {
                    self.tc_event_constructor(&native.to_string(), &c.arguments, c.span);
                    return Ty::Void;
                }
                self.err(c.span, format!("`{cls}` has no base class"));
                return Ty::Void;
            };
            let dynamic_base = self.a.class_base_signatures.contains_key(&cls);
            let sig = self.a.class_base_signatures.get(&cls).cloned()
                .unwrap_or_else(|| self.a.classes[&base].constructor_type());
            // Synthesized forwarding constructors (`constructor() { super(...arguments); }`)
            // pass the derived constructor's own parameters straight to the base constructor.
            let forward_arguments = c.arguments.len() == 1
                && matches!(
                    &c.arguments[0],
                    Argument::SpreadElement(sp)
                        if matches!(sp.argument.without_parentheses(), Expression::Identifier(id) if id.name == "arguments" && self.sym_of(id).is_none())
                );
            if forward_arguments {
                let own_params = self.a.classes[&cls].ctor.clone().unwrap_or_default();
                let min_args = sig.required_count();
                if own_params.len() < min_args {
                    self.err(
                        c.span,
                        format!("`super` takes at least {min_args} argument(s), got {}", own_params.len()),
                    );
                }
                for (i, got) in own_params.iter().enumerate() {
                    if let Some(want) = sig.params.get(i) {
                        self.check_assign(c.span, got, want);
                    }
                }
                return Ty::Void;
            }
            if dynamic_base && !self.type_params.is_empty() && !sig.rest {
                let prev_arity = self.cast_arity;
                self.cast_arity = Some(usize::MAX);
                self.tc_call_args_rest(c, &sig.params, sig.min_args, sig.rest, "`super`");
                self.cast_arity = prev_arity;
            } else {
                self.tc_call_args_rest(c, &sig.params, sig.min_args, sig.rest, "`super`");
            }
            return Ty::Void;
        }
        if let Some(t) = self.tc_call_apply(c) {
            return t;
        }
        if let Some(t) = self.tc_asserted_method(c, hint) {
            return t;
        }
        if let Some(t) = self.tc_bind(c) {
            return t;
        }
        if let Expression::StaticMemberExpression(m) = &c.callee {
            return self.tc_member_call(c, m, hint);
        }

        if let Expression::Identifier(id) = &c.callee {
            let name = id.name.as_str().to_string();
            if let Some(sym) = self.sym_of(id)
                && let Some((module, member)) = self.a.imports.get(&sym).cloned()
            {
                if module == "ffi" && member == "dlopen" {
                    return self.tc_ffi_dlopen(c, c.span);
                }
                // A member the table declares and does not build. This
                // path read the signature alone, so a refusal reached
                // through `import { x } from "node:y"` said nothing and
                // only the builder caught it; `check` is what a program
                // author runs.
                if let Some(entry) = crate::api::find(&module, &member)
                    && let Some(why) = entry.lower.unbuilt(&module, &member)
                {
                    self.err(c.span, why);
                    return (entry.ret)(&Ty::Void);
                }
                let Some(sg) = self.api_callable(&module, &member, c.span) else {
                    self.err(c.span, format!("`{module}.{member}` is not callable"));
                    return Ty::Error;
                };
                let n = c.arguments.len();
                if n < sg.min || (!sg.variadic && n > sg.params.len()) {
                    self.err(c.span, format!("`{member}` takes {}..{} argument(s)", sg.min, sg.params.len()));
                }
                // A member whose result the receiver cannot describe says
                // so with a rule, and a module function has no receiver at
                // all: `dns.lookup` answers a record, which is a shape the
                // rule interns and the signature has no way to spell. This
                // path used to read `sg.ret` alone, so every such member
                // answered the `_` its line declares, which is `void`.
                if let Some(entry) = crate::api::find(&module, &member)
                    && let Some(t) = self.ret_rule(entry, c)
                {
                    return t;
                }
                // Every argument, not the ones a `zip` with the declared
                // parameters happens to reach: a variadic member declares
                // none at all, so `import { join } from "node:path"` then
                // `join(a, b)` type-checked neither. What that costs is
                // not only the check -- an expression nobody typed has no
                // type on its node, so a module-level `const` it reads is
                // never marked as captured and the builder cannot find it.
                let tail_fn = self.tail_is_callback(c);
                for (i, arg) in c.arguments.iter().enumerate() {
                    if let Argument::SpreadElement(sp) = arg {
                        let want = sg.params.last().cloned().unwrap_or(Ty::Void);
                        self.tc_spread_arg(sp, sg.variadic, &want);
                        continue;
                    }
                    let Some(e) = arg.as_expression() else { continue };
                    match crate::api::param_at(&sg.params, n, i, tail_fn) {
                        // A `_` parameter is the table saying it has
                        // nothing true to write in that position, and the
                        // member's own lowering is what reads it. The
                        // other three paths read it that way and this one
                        // checked it against `void`, so
                        // `import { writeFile } from "node:fs"` refused
                        // the data it was handed.
                        Some(want) if *want == Ty::Void => {
                            self.tc_expr(e, None);
                        }
                        Some(_) if crate::api::find(&module, &member).is_some_and(|m| Self::options_as_value(m, i, e)) => {
                            self.tc_expr(e, None);
                        }
                        Some(want) => {
                            let got = self.tc_expr(e, Some(want));
                            let defaults = crate::api::find(&module, &member).is_some_and(|m| m.defaults_at(i));
                            let want = if defaults && !want.is_opt() { want.clone().opt() } else { want.clone() };
                            self.check_assign(e.span(), &got, &want);
                        }
                        None => {
                            self.tc_expr(e, None);
                        }
                    }
                }
                return sg.ret;
            }
            if self.sym_of(id).is_none() && name == "taskGroup" {
                return self.tc_task_group(c);
            }
            if self.sym_of(id).is_none() && name == "Array" {
                return self.tc_array_ctor(
                    c.span,
                    c.type_arguments.as_deref(),
                    &c.arguments,
                    hint,
                );
            }
            if self.sym_of(id).is_none()
                && let Some(t) = self.tc_global_fn_call(&name, c)
            {
                return t;
            }
            if let Some(sym) = self.sym_of(id)
                && let Some((file, f)) = self.local_generics.get(&sym).copied()
            {
                return self.tc_local_generic_call(c, sym, file, f, hint);
            }
            if let Some(sym) = self.sym_of(id)
                && let Some((_, f)) = self.local_plain.get(&sym).copied()
                && let Some(t) = self.tc_local_specialised_call(c, sym, f)
            {
                return t;
            }
            if let Some(sym) = self.sym_of(id) {
                self.opaque_record_arguments(c, sym);
            }
            if let Some(sym) = self.sym_of(id)
                && let Some(t) = self.tc_const_arrow_specialised_call(c, sym)
            {
                return t;
            }
            let shadowed = self.sym_of(id).is_some_and(|s| self.var_ty_of(s).is_some());
            let is_top_level = {
                let scoping = self.sem().scoping();
                id.reference_id
                    .get()
                    .and_then(|rid| scoping.get_reference(rid).symbol_id())
                    .is_some_and(|s| scoping.symbol_scope_id(s) == scoping.root_scope_id())
            };
            // A generic function has no signature yet: which one this call
            // wants is decided from what it was given, and the body it names
            // is compiled for that answer alone. A top-level `const` under a
            // generic annotation is a value too, and the value's type is what
            // shadows here; the call by name is the function's — but a local
            // variable or parameter in a nested scope really shadows it.
            let file = self.file as usize;
            if let Some(g) = self.generic_fns[file].get(&name).cloned()
                && (!shadowed
                    || (is_top_level
                        && g.body.is_some()
                        && matches!(g.decl, GenericSyntax::Sig(_) | GenericSyntax::FnType(_))))
            {
                return self.tc_generic_call(c, &g, hint);
            }
            if let Some(sig) = self.fn_sig(&name).cloned().filter(|_| !shadowed) {
                // While `infer_params` is running, a call to a function whose
                // parameters have no types is the evidence rather than
                // something to check: the arguments are typed for what they
                // say, and nothing is checked or specialised against a
                // parameter that is not decided yet.
                if self.probing
                    && let Some(key) = self.fn_key(&name).cloned()
                    && self.unsettled.contains(&key)
                {
                    self.observe_args(&key, c);
                    // Its return is not decided either: a body typed
                    // against a parameter that is still a placeholder
                    // answers nothing worth believing, and `PENDING`
                    // is what the caller reads as "not yet".
                    return PENDING;
                }
                // A structural parameter handed a layout that merely contains
                // it compiles the callee again against that layout, the same
                // way a type argument picks a body. `runMain` is not generic
                // and still takes a `CommandDef` whose `args` is whatever the
                // call declared.
                let sig = if let Some(key) = self.specialise_plain(c, &name, &sig)
                    && let Some(specialised) = self.a.fns.get(&key).cloned()
                {
                    self.a.call_target.insert((self.scope, c.node_id()), key);
                    specialised
                } else { sig };
                let what = format!("`{name}`");
                if let Some(picked) = self.check_overloads(c, &name, hint) {
                    self.tc_arguments_with_abi(&c.arguments, c.span,
                        ArgumentTypes { params: &picked.params, min_args: picked.min_args, rest: picked.rest },
                        Some(ArgumentTypes { params: &sig.params, min_args: sig.min_args, rest: sig.rest }), &what);
                    let ret = self.inferred_call_result(&sig);
                    let narrow = overload_result(&sig, &picked);
                    if narrow != ret {
                        self.record_narrow_result(c.node_id(), c.span, &ret, &narrow);
                    }
                    return narrow;
                }
                return self.tc_sig_call(c, &sig, &what);
            }
        }
        // Anything else must evaluate to a function value.
        self.tc_value_call(c, hint)
    }

    /// A call to a global function declared under surface `""`, reached either
    /// directly (`String(x)`, `parseInt(s)`) or through `globalThis`/`global`.
    fn tc_global_fn_call(&mut self, name: &str, c: &'a CallExpression<'a>) -> Option<Ty> {
        if let Some(entry) = crate::api::find("", name)
            && let Some(why) = entry.lower.unbuilt_global(name)
        {
            self.err(c.span, why);
            return Some((entry.ret)(&Ty::Void));
        }
        let sg = self.api_callable("", name, c.span)?;
        let n = c.arguments.len();
        if n < sg.min || (!sg.variadic && n > sg.params.len()) {
            self.err(c.span, format!("`{name}` takes {}..{} argument(s)", sg.min, sg.params.len()));
        }
        for (arg, want) in c.arguments.iter().zip(&sg.params) {
            if let Some(e) = arg.as_expression() {
                if *want == Ty::Void {
                    self.tc_expr(e, None);
                    continue;
                }
                // `String(x)` accepts anything printable.
                let hint = if name == "String" { None } else { Some(want) };
                let got = self.tc_expr(e, hint);
                if name != "String" {
                    self.check_assign(e.span(), &got, want);
                }
            }
        }
        if let Some(entry) = crate::api::find("", name)
            && let Some(t) = self.ret_rule(entry, c)
        {
            return Some(t);
        }
        Some(sg.ret)
    }

    /// The class whose prototype the call's first argument names,
    /// `C.prototype` with `C` a class of the program's own.
    fn prototype_target(&self, c: &'a CallExpression<'a>) -> Option<String> {
        let first = c.arguments.first()?.as_expression()?;
        let Expression::StaticMemberExpression(m) = first.without_parentheses() else { return None };
        if m.property.name.as_str() != "prototype" {
            return None;
        }
        if let Some(c) = self.class_value(&m.object) {
            return Some(c);
        }
        // A class declared inside a function, which is where a factory
        // writes one and then writes onto its prototype.
        let Expression::Identifier(id) = m.object.without_parentheses() else { return None };
        let sym = self.sym_of(id)?;
        self.a.local_class_symbols.get(&(self.scope, sym)).cloned()
    }

    /// `Object.assign(C.prototype, ...sources)`: every property of every
    /// source, less any the program deleted off it, becomes a prototype
    /// slot of `C`, at the source's type. A name the class already has as
    /// its own member is not shadowed: a method lives on the prototype
    /// too, and what the program wrote is what runs.
    fn tc_proto_assign(&mut self, c: &'a CallExpression<'a>) -> Ty {
        let Some(class) = self.prototype_target(c) else { return Ty::Error };
        let mut names: Vec<String> = Vec::new();
        for arg in c.arguments.iter().skip(1) {
            let Some(e) = arg.as_expression() else { continue };
            let t = self.tc_expr(e, None);
            let Some(idx) = t.named_shape() else {
                self.err(
                    e.span(),
                    format!("`Object.assign` onto a prototype needs a source with a declared layout, got `{}`", self.a.show(&t)),
                );
                continue;
            };
            let deleted: HashSet<String> = match e.without_parentheses() {
                Expression::Identifier(id) => self
                    .sym_of(id)
                    .and_then(|s| self.deleted.get(&s).cloned())
                    .unwrap_or_default(),
                _ => HashSet::default(),
            };
            let fields = self.a.shapes[idx as usize].fields.clone();
            for f in fields {
                if deleted.contains(&f.name) {
                    continue;
                }
                let is_method_override = self.a.classes.get(&class).is_some_and(|ci| {
                    ci.methods.contains_key(&f.name) && matches!(f.ty.inner(), Ty::Fn(_))
                });
                if is_method_override {
                    if let Some(ll_name) = self
                        .a
                        .classes
                        .get(&class)
                        .and_then(|ci| ci.methods.get(&f.name))
                        .map(|s| s.ll_name.clone())
                    {
                        if let Some(ci) = self.a.classes.get_mut(&class) {
                            ci.proto.retain(|g| g.name != f.name);
                        }
                        let slot_ty = f.ty.clone().opt();
                        let entry = self.a.proto_method_overrides.entry(ll_name).or_default();
                        match entry.iter_mut().find(|(c, m, _)| c == &class && m == &f.name) {
                            Some((_, _, t)) => *t = slot_ty,
                            None => entry.push((class.clone(), f.name.clone(), slot_ty)),
                        }
                        if !names.contains(&f.name) {
                            names.push(f.name.clone());
                        }
                    }
                    continue;
                }
                let own = self.a.classes.get(&class).is_some_and(|ci| {
                    ci.field(&f.name).is_some()
                        || ci.methods.contains_key(&f.name)
                        || ci.getters.contains_key(&f.name)
                });
                if own {
                    continue;
                }
                if let Some(ci) = self.a.classes.get_mut(&class) {
                    match ci.proto.iter_mut().find(|g| g.name == f.name) {
                        Some(g) => g.ty = f.ty.clone(),
                        None => ci.proto.push(Field {
                            optional: false,
                            name: f.name.clone(),
                            ty: f.ty.clone(),
                            repr: Repr::F64,
                        }),
                    }
                }
                if !names.contains(&f.name) {
                    names.push(f.name.clone());
                }
            }
        }
        self.a.proto_assigns.insert((self.scope, c.node_id()), (class, names));
        Ty::Void
    }

    /// `Object.defineProperty(x, k, { value, ... })` where `x` is an instance
    /// of a class with a field `k`: the value is checked against the field
    /// and the call is that store. Answers nothing where the target is not
    /// one, which leaves the table to say what a descriptor cannot do here.
    fn tc_define_own(&mut self, c: &'a CallExpression<'a>) -> Option<Ty> {
        let (target, key, descriptor) = crate::infer::define_property_call(c)?;
        if self.a.proto_defines.contains(&c.node_id()) {
            return Some(self.tc_expr(target, None));
        }
        if let Expression::StaticMemberExpression(m) = &c.callee
            && let Expression::Identifier(id) = &m.object
            && self.sym_of(id).is_some()
        {
            return None;
        }
        let quiet = std::mem::replace(&mut self.quiet, true);
        let t = self.tc_expr(target, None);
        self.quiet = quiet;
        let Ty::Class(class) = t.inner().clone() else { return None };
        let name = self.key_name_of(key)?;
        let field = self.a.classes.get(&class).and_then(|ci| ci.field(&name)).map(|(i, f)| (i, f.clone()));
        let getter_ty = if field.is_none() {
            let mut cur = Some(class.as_str());
            let mut depth = 0u32;
            let mut found = None;
            while let Some(c_name) = cur {
                let Some(ci) = self.a.classes.get(c_name) else { break };
                if let Some(sig) = ci.getters.get(&name) {
                    found = Some(sig.ret.clone());
                    break;
                }
                if depth >= 32 {
                    break;
                }
                depth += 1;
                cur = ci.base.as_deref();
            }
            found
        } else {
            None
        };
        if field.is_none() && getter_ty.is_none() && class == "Error" {
            return None;
        }
        self.tc_expr(target, None);
        let value_ty = if let Some((_, field)) = field {
            field.ty
        } else if let Some(getter_ty) = getter_ty.clone() {
            getter_ty
        } else {
            self.err(
                c.span,
                format!(
                    "`{class}` has no property `{}`: a property `Object.defineProperty` puts on an instance is one the class declares, or one its constructor defines the same way",
                    shown_key(&name)
                ),
            );
            return Some(Ty::Error);
        };
        for prop in &descriptor.properties {
            let ObjectPropertyKind::ObjectProperty(pr) = prop else { continue };
            match crate::infer::prop_name(&pr.key).as_deref() {
                Some("value") => {
                    let got = self.tc_expr(&pr.value, Some(&value_ty));
                    self.check(pr.value.span(), &got, &value_ty);
                }
                Some("writable" | "enumerable" | "configurable") => {
                    let got = self.tc_expr(&pr.value, Some(&Ty::Bool));
                    self.check(pr.value.span(), &got, &Ty::Bool);
                }
                _ => {
                    self.err(pr.span, "a property descriptor here has `value`, `writable`, `enumerable` and `configurable`");
                }
            }
        }
        if let Some(getter_ty) = getter_ty {
            let _ = self.compatible(&getter_ty, &Ty::Unknown);
            self.a.getter_own_defines.insert((class.clone(), name.clone()), getter_ty);
        }
        self.a.own_defines.insert((self.scope, c.node_id()), (class.clone(), name));
        Some(Ty::Class(class))
    }

    /// The members of a union every one of which is a function, which is
    /// what a value holding one of several closures is typed as.
    pub(super) fn fn_sum_members(&self, callee: &Ty) -> Option<Vec<crate::ty::FnTy>> {
        if !matches!(callee.inner(), Ty::Sum(_)) {
            return None;
        }
        let members = self.a.tagged_members(callee.inner())?;
        let fns: Vec<crate::ty::FnTy> = members
            .iter()
            .filter_map(|m| match m {
                Ty::Fn(f) if !f.construct => Some((**f).clone()),
                _ => None,
            })
            .collect();
        (!fns.is_empty() && fns.len() == members.len()).then_some(fns)
    }

    /// A call through a union of functions, `(() => string) | (() => number)`:
    /// the value is one of them and which is the tag's to say, so the
    /// arguments have to suit every member and the answer is any of theirs.
    fn tc_fn_sum_call(&mut self, c: &'a CallExpression<'a>, members: &[crate::ty::FnTy]) -> Ty {
        let what = "this function";
        // A `Function` among them makes the call `tsc`'s untyped one: no
        // signature says what the arguments are, so each is typed for what
        // it is and every member is called with them, a member that takes
        // fewer dropping the rest as a JavaScript function does.
        if members.iter().any(|m| m.any) {
            for a in &c.arguments {
                match a {
                    Argument::SpreadElement(sp) => {
                        self.tc_expr(&sp.argument, None);
                    }
                    _ => {
                        if let Some(e) = a.as_expression() {
                            self.tc_expr(e, None);
                        }
                    }
                }
            }
            let mut returns = UnionParts::default();
            for m in members {
                self.collect_member(m.ret.clone(), &mut returns);
            }
            return self.assemble_union(c.span, returns);
        }
        // In JS units and generic instantiations, calling a union of functions
        // with correlated union arguments (`processes[key](src, opts[key], isFrag)`)
        // dispatches to each arm at runtime; check that each argument fits at
        // least one arm (or, in TS generics, every tagged member of its union
        // fits some arm, registering boxing/views for each matching pair).
        let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
        if is_js || !self.type_params.is_empty() {
            let mut arg_tys = Vec::with_capacity(c.arguments.len());
            for (i, a) in c.arguments.iter().enumerate() {
                match a {
                    Argument::SpreadElement(sp) => {
                        let t = self.tc_expr(&sp.argument, None);
                        self.spread_arg(sp, &t);
                        arg_tys.push(None);
                    }
                    _ => {
                        if let Some(e) = a.as_expression() {
                            let hint = (!is_js).then(|| {
                                let mut wants = members.iter().filter_map(|m| m.argument_type(i));
                                let first = wants.next();
                                first.filter(|f| wants.all(|w| w == *f))
                            }).flatten();
                            arg_tys.push(Some((e.span(), self.tc_expr(e, hint.as_ref()))));
                        }
                    }
                }
            }
            for (i, item) in arg_tys.iter().enumerate() {
                let Some((span, got)) = item else { continue };
                let wants: Vec<Ty> = members.iter().filter_map(|m| m.argument_type(i)).collect();
                if wants.is_empty() {
                    continue;
                }
                let mut direct = false;
                for w in &wants {
                    if self.compatible(got, w) {
                        direct = true;
                    }
                }
                let member_fits = !direct
                    && self.a.tagged_members(got.inner()).is_some_and(|gms| {
                        if is_js {
                            gms.iter().any(|gm| wants.iter().any(|w| self.compatible(gm, w)))
                        } else {
                            !gms.is_empty()
                                && gms.iter().all(|gm| {
                                    let mut ok = false;
                                    for w in &wants {
                                        if self.compatible(gm, w) {
                                            ok = true;
                                        }
                                    }
                                    ok
                                })
                        }
                    });
                if !direct && !member_fits {
                    self.check_assign(*span, got, &wants[0]);
                }
            }
            let mut returns = UnionParts::default();
            for m in members {
                self.collect_member(m.ret.clone(), &mut returns);
            }
            return self.assemble_union(c.span, returns);
        }
        // The arguments are typed against the member taking the most of
        // them, as `tsc` joins the signatures; one taking fewer is handed the
        // ones it declares, the rest evaluated and dropped as a JavaScript
        // function drops them.
        let widest = members.iter().max_by_key(|m| if m.rest { usize::MAX } else { m.params.len() }).unwrap_or(&members[0]);
        self.tc_call_args_rest(c, &widest.params, widest.min_args, widest.rest, what);
        let n = c.arguments.len();
        for m in members {
            if std::ptr::eq(m, widest) {
                continue;
            }
            let spread = c.arguments.iter().any(|a| a.as_expression().is_none());
            if !spread && n < m.min_args {
                self.err(
                    c.span,
                    format!("a member of this union of functions takes {}..{} argument(s), got {n}", m.min_args, m.params.len()),
                );
            }
            for (i, a) in c.arguments.iter().enumerate() {
                let Some(e) = a.as_expression() else { continue };
                let Some(want) = m.argument_type(i) else { continue };
                let got = self.ty_at(e.node_id());
                self.check_assign(e.span(), &got, &want);
            }
        }
        let mut returns = UnionParts::default();
        for m in members {
            self.collect_member(m.ret.clone(), &mut returns);
        }
        self.assemble_union(c.span, returns)
    }

    /// A call to a member of a module, `m.f(x)`, whether the module is
    /// named by a binding or held as a value the receiver was typed as.
    fn tc_module_member_call(
        &mut self,
        dep: Dep,
        prop: &str,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
        hint: Option<&Ty>,
    ) -> Ty {
        if let Dep::File(file) = dep
            && let Some((module, member)) = self.builtin_reexport(file, prop)
        {
            return self.tc_module_member_call(Dep::Builtin(module), &member, c, m, hint);
        }
        if let Dep::Builtin(module) = dep
            && let Some(f) = self.overlay_member(module, prop)
        {
            return self.tc_module_member_call(Dep::File(f), prop, c, m, hint);
        }
        let prop = prop.to_string();
        // A `const` holding a function is a value in a module slot,
        // so a call to it is the indirect one any function value
        // gets. The export list carries no `func` for one, and this
        // path knew only that, so `Effect.map(...)` read as `map` is
        // not a function: that is Effect's whole public surface.
        if let Dep::File(file) = dep
            && let Some(symbol) = self.exports[file as usize].get(&prop).and_then(|export| export.var)
        {
            self.ensure_const_type(symbol);
        }
        // A `const` under a generic annotation is a value too, and a
        // call by name is the function's: the body compiled for this
        // call rather than the entry compiled at the bounds.
        if let Dep::File(file) = dep
            && let Some(g) = self.exports[file as usize].get(&prop).and_then(|e| e.generic_fn.clone())
            && g.body.is_some()
            && matches!(g.decl, GenericSyntax::Sig(_) | GenericSyntax::FnType(_))
        {
            return self.tc_generic_call(c, &g, hint);
        }
        if crate::infer::module_value_fn(&self.a, dep, &prop) {
            return self.tc_value_call(c, hint);
        }
        self.tc_module_call(dep, &prop, c, m.span, hint)
    }

    /// A call whose callee is a value rather than a name the tables carry: a
    /// closure in a variable, a field holding one, the answer of another call,
    /// or a `const` a module exported. It is the last thing `tc_call` tries
    /// and the first thing a module member reaching for one needs.
    pub(super) fn tc_value_call(&mut self, c: &'a CallExpression<'a>, hint: Option<&Ty>) -> Ty {
        let callee = self.tc_expr(&c.callee, None);
        if callee == Ty::Any
            || (self.graph.unit(self.file).program.source_type.is_javascript() && callee == Ty::Unknown)
        {
            let function = crate::ty::FnTy::any_fn();
            self.tc_call_args_rest(c, &function.params, function.min_args, function.rest, "this function");
            return Ty::Any;
        }
        if let Some(t) = self.curried_call(c, &callee, hint) {
            return t;
        }
        // A callee whose type is `never` is one an error has already been
        // reported for. Reporting a second here is how one undefined name
        // produced four errors, three of them about the recovery type rather
        // than about anything the program wrote.
        if matches!(callee.inner(), Ty::Never | Ty::Error) {
            let is_never = *callee.inner() == Ty::Never;
            for a in &c.arguments {
                match a {
                    Argument::SpreadElement(sp) => {
                        let at = self.tc_expr(&sp.argument, None);
                        if is_never {
                            match at.inner() {
                                Ty::Array(e) => {
                                    let _ = self.compatible(e, &Ty::Unknown);
                                }
                                Ty::Tuple(parts) => {
                                    for p in parts.iter() {
                                        let _ = self.compatible(p, &Ty::Unknown);
                                    }
                                }
                                Ty::OpenTuple(ot) => {
                                    for p in &ot.head {
                                        let _ = self.compatible(p, &Ty::Unknown);
                                    }
                                    let _ = self.compatible(&ot.rest, &Ty::Unknown);
                                }
                                _ => {
                                    let _ = self.compatible(&at, &Ty::Unknown);
                                }
                            }
                        }
                    }
                    _ => {
                        if let Some(e) = a.as_expression() {
                            let at = self.tc_expr(e, None);
                            if is_never {
                                let _ = self.compatible(&at, &Ty::Unknown);
                            }
                        }
                    }
                }
            }
            // A `never`-narrowed callee (for instance after an exhaustive guard
            // with `@ts-expect-error`) still lowers to a dynamic call whose
            // runtime result is unknown (`any`), whereas an already-errored
            // callee stays `Ty::Error` so downstream operations do not report
            // secondary errors on it.
            return if is_never { Ty::Any } else { Ty::Error };
        }
        // A C function, whose signature travels on the value: what it takes
        // and what it answers are the C types the `dlopen` named, and `int32`
        // and `float64` are both `number` here, so the check is against those
        // rather than against a `Ty::Fn` that could not tell them apart.
        if let Ty::Foreign(sig) = callee.inner().clone() {
            return self.tc_foreign_call(c, &sig, c.span);
        }
        if let Some(members) = self.fn_sum_members(&callee) {
            if callee.is_opt() && !c.optional {
                if self.checked_present(c.callee.node_id())
                    || self.graph.unit(self.file).program.source_type.is_javascript()
                {
                    self.a.implied_present.insert(c.callee.node_id());
                } else {
                    self.err(c.span, "this function may be undefined; call it with `?.()`");
                }
            }
            let out = self.tc_fn_sum_call(c, &members);
            return if callee.is_opt() && c.optional { out.opt() } else { out };
        }
        if let Ty::Module(dep) = callee.inner().clone() {
            match dep {
                // `import assert from "node:assert"; assert(val, msg)` and
                // `import assert from "node:assert/strict"; assert(val, msg)`
                // invoke `assert.ok` directly in Node.
                Dep::Builtin(module @ ("assert" | "assert.strict")) => {
                    return self.tc_module_call(Dep::Builtin(module), "ok", c, c.span, hint);
                }
                // `import test from "node:test"; test("name", () => {})`
                // invokes the exported `test` function directly in Node.
                Dep::File(f)
                    if self
                        .graph
                        .unit(f)
                        .path
                        .to_string_lossy()
                        .replace('\\', "/")
                        .ends_with("lib/node/test/index.ts") =>
                {
                    return self.tc_module_call(Dep::File(f), "test", c, c.span, hint);
                }
                Dep::Builtin("module") => {
                    self.err(
                        c.span,
                        "`module` is declared and not built: this loads or resolves code by a \
                         name computed at run time, and every import here is resolved while \
                         compiling",
                    );
                    return Ty::Error;
                }
                _ => {}
            }
        }
        let Ty::Fn(ft) = callee.inner().clone() else {
            if *callee.inner() != Ty::Error {
                self.err(c.span, format!("`{callee}` is not callable"));
            }
            return Ty::Error;
        };
        // `f?.(x)` is the callee itself being the optional link, so a nullish
        // one is the answer rather than an error, and the answer is then
        // `undefined` on that branch.
        if callee.is_opt() && !c.optional {
            if self.checked_present(c.callee.node_id())
                || self.graph.unit(self.file).program.source_type.is_javascript()
            {
                self.a.implied_present.insert(c.callee.node_id());
            } else {
                self.err(c.span, "this value may be null; narrow it before calling");
            }
        }
        if ft.construct && !ft.callable_constructor {
            self.err(c.span, "a constructor must be invoked with `new`");
            return Ty::Error;
        }
        // An overload set: the type is the widest of its signatures, which is
        // the one entry a closure has, and every call any signature accepts
        // fits it. What the widest does *not* say is which calls those are,
        // so the set is checked first, in declaration order and first match
        // wins, which is `tsc`'s rule. Without it `newResponse(data, init,
        // headers)` fits the widest and matches neither of the two.
        // The signature the call matched, which is what it answers. A closure
        // is one value with one entry, so what the *value* declares is the
        // widest of the set and the answer is read out of that: where the two
        // differ the widest is a sum, the entry really did build one, and the
        // read is the tag test `checked_narrow` makes. `Analysis::narrow_call`
        // is what the builder reads it back from, so the two halves cannot
        // disagree about which member.
        let mut matched = None;
        // A generic member resolved for this call, whose parameters are what
        // the arguments are checked against and whose result is the answer:
        // the entry's own is the widest, and reading the answer out of it is
        // the same narrowing an overload's is.
        let mut instantiated: Option<crate::infer::Instantiated> = None;
        if let Some(set) = ft.overloads {
            let before_fit = self.errors.len();
            match self.overload_call_fits(c, set, hint) {
                Err(()) => {
                    if !callee.is_opt()
                        && let Some((symbol, g)) = self.dual_data_first_generic(c)
                    {
                        self.errors.truncate(before_fit);
                        self.a.captured.insert(symbol);
                        let result = self.tc_generic_call(c, &g, hint);
                        if self.a.call_target.contains_key(&(self.scope, c.node_id())) {
                            self.a.static_alias_calls.insert((self.scope, c.node_id()));
                        }
                        return result;
                    }
                    let after_fit = self.errors.len();
                    for a in &c.arguments {
                        if let Some(e) = a.as_expression() {
                            self.tc_expr(e, None);
                        }
                    }
                    // For a 1-signature call, if re-typing the arguments emitted
                    // the real inner error, drop the duplicate "no signature..."
                    // diagnostic that `overload_call_fits` added right before it.
                    if self.errors.len() > after_fit
                        && after_fit == before_fit + 1
                        && self.a.fn_sets.get(set as usize).is_some_and(|s| s.len() == 1)
                    {
                        self.errors.remove(before_fit);
                    }
                    return Ty::Error;
                }
                Ok(Some((i, Some(inst)))) => {
                    matched = Some(inst.ret.clone()).filter(|r| *r != ft.ret);
                    let _ = i;
                    instantiated = Some(inst);
                }
                Ok(i) => {
                    if let Some(overload) = i
                        .and_then(|(i, _)| self.a.fn_sets.get(set as usize)?.get(i)).cloned()
                    {
                        matched = Some(overload.ret).filter(|ret| *ret != ft.ret);
                        if let Some(predicate) = overload.predicate {
                            self.call_predicates.insert((self.scope, c.node_id()), predicate);
                        }
                    }
                }
            }
        }
        // A function type carries whether its last parameter is a rest, so a
        // call through one packs what is left into it exactly as a call to a
        // named function does. Checking argument against parameter by position
        // instead read `f("x", "y")` on a `(...paths: string[]) => string` as
        // a `string` where a `string[]` was wanted.
        match &instantiated {
            Some(inst) => {
                if let Some(predicate) = &inst.predicate {
                    self.call_predicates.insert((self.scope, c.node_id()), predicate.clone());
                }
                self.tc_arguments_with_abi(
                    &c.arguments,
                    c.span,
                    ArgumentTypes {
                        params: &inst.params,
                        min_args: inst.min_args,
                        rest: inst.rest,
                    },
                    Some(ArgumentTypes {
                        params: &ft.params,
                        min_args: ft.min_args,
                        rest: ft.rest,
                    }),
                    "this function",
                );
            }
            None => {
                if ft.overloads.is_none() {
                    let predicate = self
                        .value_symbol(&c.callee)
                        .and_then(|sym| self.a.var_predicate.get(&sym).cloned())
                        .or_else(|| self.callee_predicate(&c.callee));
                    if let Some(predicate) = predicate {
                        self.call_predicates.insert((self.scope, c.node_id()), predicate);
                    }
                }
                let (params, rest) = self.through_bound(&c.callee, &ft);
                self.tc_call_args_rest(c, &params, ft.min_args, rest, "this function");
            }
        }
        let ret = ft.ret.clone();
        if let Some(narrow) = matched {
            if matches!(ret.inner(), Ty::Sum(_)) && matches!(narrow.inner(), Ty::Fn(_)) {
                let _ = self.compatible(&ret, &Ty::Unknown);
            }
            self.record_narrow_result(c.node_id(), c.span, &ret, &narrow);
            return if c.optional && callee.is_opt() { narrow.opt() } else { narrow };
        }
        if c.optional && callee.is_opt() { ret.opt() } else { ret }
    }

    /// Checks a call against a signature. Everything past the fixed parameters
    /// goes to the rest, so `f(a, b, c)` against `f(a, ...more)` checks `b`
    /// and `c` against the element type rather than against nothing.
    /// The types the arguments take under each candidate signature, and which
    /// one they fit.
    ///
    /// Typed once per candidate rather than once with no hint at all. A lambda
    /// takes its parameter types from the position it is written in, and an
    /// overload set is exactly the case where that position has more than one
    /// answer: `test(name, (t) => t.assert.ok(x))` has nothing to say what `t`
    /// is until a signature is being tried, and typing it hintless first made
    /// it a `number` and every member on it an error. `tc_sig_call` types every
    /// argument again against whichever signature is picked, so the trial is
    /// not what the call ends up believing.
    /// `call` is the call being resolved, whose overload the check stage
    /// chooses where it resolves one: only that one is then fitted, which is
    /// `tsc`'s choice and not a second search beside it.
    fn overload_fit(
        &mut self,
        args: &[&'a Expression<'a>],
        overloads: &[crate::infer::Overload],
        generic: GenericOverloadSite<'a, '_>,
        call: Option<&'a CallExpression<'a>>,
    ) -> (Option<(usize, Option<crate::infer::Instantiated>)>, Vec<Ty>) {
        let only = call
            .and_then(|c| self.checked_overload(c.node_id()))
            .filter(|i| *i < overloads.len());
        let fit = self.overload_fit_from(args, overloads, generic, only);
        // The check stage's choice read over a class instance this compiler
        // made at wider arguments, `HonoRequest` at `string` where `tsc` has
        // the route's literal: that signature may take nothing here, and the
        // call is then the first of the set that does take it.
        // Likewise, when `infer` and `crates/checker` have different overload
        // lists (e.g. `.d.ts` companion interface vs merged `declare global`),
        // `only` can point at a wider fallback overload past an earlier exact
        // string-literal overload that matches the literal argument directly.
        if fit.0.is_none() && only.is_some() {
            return self.overload_fit_from(args, overloads, generic, None);
        }
        if let Some(k) = only
            && k > 0
            && fit.0.as_ref().is_some_and(|(idx, inst)| *idx == k && inst.is_none())
            && args.iter().enumerate().any(|(pos, e)| {
                if let Expression::StringLiteral(lit) = e.without_parentheses() {
                    let s = lit.value.as_str();
                    let k_is_lit = overloads[k]
                        .argument_type(pos)
                        .is_some_and(|t| matches!(t.inner(), Ty::StrLit(w) if w == s));
                    !k_is_lit
                        && overloads[..k].iter().any(|earlier| {
                            earlier.takes(args.len())
                                && earlier
                                    .argument_type(pos)
                                    .is_some_and(|t| matches!(t.inner(), Ty::StrLit(w) if w == s))
                        })
                } else {
                    false
                }
            })
        {
            let earlier = self.overload_fit_from(args, overloads, generic, None);
            if earlier.0.is_some() {
                return earlier;
            }
        }
        fit
    }

    fn overload_fit_from(
        &mut self,
        args: &[&'a Expression<'a>],
        overloads: &[crate::infer::Overload],
        generic: GenericOverloadSite<'a, '_>,
        only: Option<usize>,
    ) -> (Option<(usize, Option<crate::infer::Instantiated>)>, Vec<Ty>) {
        // The check stage chose this signature, or there is only the one, so
        // an error inside an argument, a lambda's body, is that error and not
        // a signature that failed to fit: it is reported where it is when the
        // arguments are typed again for the call, and the call takes the
        // signature. Errors tell candidates apart only where there are two.
        let decided = only.is_some() || overloads.len() == 1;
        let quiet = std::mem::replace(&mut self.quiet, true);
        let previous_errors = self.quiet_errors;
        let mut shown: Vec<Ty> = Vec::new();
        let mut hit = None;
        for (i, o) in overloads.iter().enumerate() {
            if only.is_some_and(|k| k != i) {
                continue;
            }
            // A member with type parameters of its own is read again for
            // this call rather than at its bounds: `GenericMember` says why.
            let member = generic.and_then(|(_, members, _)| members.get(i).cloned().flatten());
            if let Some(member) = member
                && let Some((c, _, hint)) = generic
                && let Some(inst) = self.generic_member_fit(c, args, &member, o, hint, decided)
            {
                hit = Some((i, Some(inst)));
                break;
            }
            if !o.takes(args.len()) {
                continue;
            }
            let wants: Vec<Option<Ty>> = (0..args.len()).map(|j| o.argument_type(j)).collect();
            let errors = self.quiet_errors;
            let got: Vec<Ty> = args
                .iter()
                .zip(&wants)
                .map(|(e, want)| self.tc_expr(e, want.as_ref()))
                .collect();
            if (decided || self.quiet_errors == errors)
                && wants.iter().zip(&got).all(|(w, g)| w.as_ref().is_some_and(|w| self.compatible(g, w))) {
                hit = Some((i, None));
                shown = got;
                break;
            }
            // What the message says where nothing fits: the first candidate's
            // reading of the arguments, which is the one a reader compares
            // against the list of signatures.
            if shown.is_empty() {
                shown = got;
            }
        }
        if hit.is_none() && shown.is_empty() {
            shown = args.iter().map(|e| self.tc_expr(e, None)).collect();
        }
        self.quiet = quiet;
        self.quiet_errors = previous_errors;
        (hit, shown)
    }

    /// A call through the answer of a generic function's call, where that
    /// answer's signature has type parameters of its own: `TaggedError<Self>
    /// (id)(tag, fields)`, which is how Effect writes every factory.
    ///
    /// The closure the outer call answers is one body compiled once, at the
    /// inner signature's bounds, so what the inner call hands it has to be
    /// what that body reads, and a literal of layouts is not the record the
    /// bound names. So the outer function is made again for this call, with
    /// the inner parameters bound beside its own: `GenericFn::inner` keeps
    /// them bound through the outer's declared return, which then resolves
    /// to the concrete inner signature, and the closure the outer body
    /// returns is typed against that and compiled for it. The outer call is
    /// retargeted to the new instance, and the inner call is an ordinary
    /// call through the concrete signature.
    ///
    /// `None` where the callee is not that shape, or no member binds, which
    /// leaves the call to the value path and its entry.
    fn curried_call(&mut self, c: &'a CallExpression<'a>, callee: &Ty, hint: Option<&Ty>) -> Option<Ty> {
        struct CurriedHit {
            k2: String,
            sig2_ret: Ty,
            concrete_ret: Ty,
            params: Vec<Ty>,
            min_args: usize,
            rest: bool,
            ret: Ty,
        }

        let Expression::CallExpression(outer) = c.callee.without_parentheses() else { return None };
        let Ty::Fn(ft) = callee.inner() else { return None };
        let set = ft.overloads?;
        let members = self.generic_sets.get(&set).cloned()?;
        if members.iter().all(Option::is_none) {
            return None;
        }
        let key = self.a.call_target.get(&(self.scope, outer.node_id())).cloned()?;
        let (g, outer_args) = self.instance_args.get(&key).cloned()?;
        let written: Vec<&'a TSType<'a>> = match &c.type_arguments {
            Some(a) => a.params.iter().collect(),
            None => Vec::new(),
        };
        let multi = members.len() > 1;
        let preferred = if multi {
            self.checked_overload(c.node_id()).filter(|&i| i < members.len())
        } else {
            None
        };
        let mut order: Vec<usize> = Vec::with_capacity(members.len());
        if let Some(p) = preferred {
            order.push(p);
        }
        for i in 0..members.len() {
            if preferred != Some(i) {
                order.push(i);
            }
        }
        let plain_args = c.arguments.iter().all(|a| a.as_expression().is_some());
        let mut selected: Option<CurriedHit> = None;
        let mut fallback: Option<CurriedHit> = None;
        for i in order {
            let Some(member) = members[i].as_ref() else { continue };
            let depth = self.type_params.len();
            let prev_caller = self.caller_scope.replace(depth);
            self.type_params.extend(member.env.iter().cloned());
            let before = self.errors.len();
            let prev_quiet_errors = self.quiet_errors;
            let quiet = std::mem::replace(&mut self.quiet, true);
            let bound = self.read_type_args(
                super::generic::CallSite { span: c.span, node: Some(c.node_id()) },
                &g.name,
                &member.params,
                member.file,
                &written,
                member.decl,
                &c.arguments,
                hint,
            );
            self.quiet = quiet;
            self.quiet_errors = prev_quiet_errors;
            self.errors.truncate(before);
            self.type_params.truncate(depth);
            self.caller_scope = prev_caller;
            let Some(inner_args) = bound else { continue };
            let mut g2 = g.clone();
            g2.inner.extend(member.params.iter().map(|p| p.name.clone()));
            g2.params.extend(member.params.iter().cloned());
            let mut full = outer_args.clone();
            full.extend(inner_args);
            let Some(k2) = self.instantiate_fn(&g2, full, &[]) else { continue };
            let Some(sig2) = self.a.fns.get(&k2).cloned() else { continue };
            let Ty::Fn(concrete) = sig2.ret.inner().clone() else { continue };
            // The member the call bound is concrete in the new instance's
            // answer; the others of its set may still be generic, and are not
            // this call's. It is the same member by position, the set having
            // been read from the same syntax.
            let (params, min_args, rest, ret) = match concrete.overloads {
                Some(s) => {
                    if self.generic_sets.get(&s).is_some_and(|m| m.get(i).is_some_and(Option::is_some)) {
                        continue;
                    }
                    let Some(o) = self.a.fn_sets.get(s as usize).and_then(|set| set.get(i)).cloned() else {
                        continue;
                    };
                    (o.params, o.min_args, o.rest, o.ret)
                }
                None => (concrete.params.clone(), concrete.min_args, concrete.rest, concrete.ret.clone()),
            };
            let hit = CurriedHit {
                k2,
                sig2_ret: sig2.ret,
                concrete_ret: concrete.ret.clone(),
                params,
                min_args,
                rest,
                ret,
            };
            if multi && plain_args {
                let sig = ArgumentTypes {
                    params: &hit.params,
                    min_args: hit.min_args,
                    rest: hit.rest,
                };
                let fits = if !sig.takes(c.arguments.len()) {
                    false
                } else {
                    let quiet = std::mem::replace(&mut self.quiet, true);
                    let speculative = std::mem::replace(&mut self.speculative, true);
                    let prev_q = self.quiet_errors;
                    let prev_e = self.errors.len();
                    let ok = c.arguments.iter().enumerate().all(|(j, arg)| {
                        let Some(e) = arg.as_expression() else { return true };
                        let Some(want) = sig.argument_type(j) else { return false };
                        let got = self.tc_expr(e, Some(want));
                        self.quiet_errors == prev_q
                            && self.errors.len() == prev_e
                            && self.compatible(&got, want)
                    });
                    self.quiet = quiet;
                    self.speculative = speculative;
                    self.quiet_errors = prev_q;
                    self.errors.truncate(prev_e);
                    ok
                };
                if !fits {
                    if fallback.is_none() {
                        fallback = Some(hit);
                    }
                    continue;
                }
            }
            selected = Some(hit);
            break;
        }
        let hit = selected.or(fallback)?;
        self.a.call_target.insert((self.scope, outer.node_id()), hit.k2);
        self.set_ty(outer.node_id(), hit.sig2_ret);
        self.tc_call_args_rest(c, &hit.params, hit.min_args, hit.rest, &format!("`{}`", g.name));
        if hit.ret != hit.concrete_ret {
            self.record_narrow_result(c.node_id(), c.span, &hit.concrete_ret, &hit.ret);
        }
        Some(hit.ret)
    }

    /// Whether a call fits a generic member of an overload set, and the
    /// signature it fits under: the type parameters bound from the arguments
    /// the way a generic `function`'s are, then the parameters and the
    /// result resolved under them in the scope the signature was read in.
    ///
    /// Quietly. Whichever member is picked has its arguments typed again
    /// against the parameters it settled on, so a message from here would
    /// say the same thing twice, and a member that does not fit is not an
    /// error in an argument but the absence of a signature for the call.
    ///
    /// And the entry's own parameters, which are what the arguments have to
    /// fit as slots. A closure is one body compiled once, at the bounds, so
    /// what a call hands it has to be what that body reads: a literal of
    /// layouts satisfies `Record<string, Constraint>` as a bound and is not
    /// one at run time, and a body walking it as a record would read fields
    /// as a table. The instantiation narrows the answer and the parameters a
    /// literal is typed against; it does not widen the entry.
    fn generic_member_fit(
        &mut self,
        c: &'a CallExpression<'a>,
        args: &[&'a Expression<'a>],
        member: &crate::infer::GenericMember<'a>,
        entry: &crate::infer::Overload,
        hint: Option<&Ty>,
        decided: bool,
    ) -> Option<crate::infer::Instantiated> {
        let fixed = member.decl.params.len();
        let min = crate::infer::decl::required_args(member.formal);
        if args.len() < min || (member.decl.rest.is_none() && args.len() > fixed) {
            return None;
        }
        let written: Vec<&'a TSType<'a>> = match &c.type_arguments {
            Some(a) => a.params.iter().collect(),
            None => Vec::new(),
        };
        // The scope the signature was read in, over the caller's: its own
        // names shadow, and a name it does not bind still resolves.
        let depth = self.type_params.len();
        let prev_caller = self.caller_scope.replace(depth);
        self.type_params.extend(member.env.iter().cloned());
        let before = self.errors.len();
        let bound = self.read_type_args(
            super::generic::CallSite { span: c.span, node: Some(c.node_id()) },
            "this function",
            &member.params,
            member.file,
            &written,
            member.decl,
            &c.arguments,
            hint,
        );
        let inst = bound.and_then(|args_map| {
            let save = self.file;
            self.file = member.file;
            self.type_params.push(args_map);
            let mut params = self.param_types(member.formal);
            let ret = match member.decl.ret {
                Some(t) => self.resolve_hinted_generic_ret(t, hint),
                None => Ty::Void,
            };
            let predicate = self.predicate_type(member.decl.ret, member.formal);
            self.type_params.pop();
            self.file = save;
            // A literal is a fresh value and is built at whatever layout its
            // position gives it, so its position is the entry's slot: built
            // at the instantiation's layout it would carry a `make` whose
            // sum is tagged one way into a body reading it the other. A
            // value with a layout of its own has to fit both.
            for (j, e) in args.iter().enumerate() {
                if matches!(e, Expression::ObjectExpression(_) | Expression::ArrayExpression(_))
                    && let Some(slot) = entry.params.get(j)
                    && j < fixed
                    && !matches!(slot.inner(), Ty::Unknown | Ty::Any)
                {
                    params[j] = slot.clone();
                }
            }
            // Loudly and then forgotten, so a literal that answers its hint's
            // type with an entry it could not fit is seen to have failed: a
            // record hint is answered as the record whatever the entries did,
            // and only the report says otherwise.
            let quiet = std::mem::replace(&mut self.quiet, false);
            let speculative = std::mem::replace(&mut self.speculative, true);
            let clean = self.errors.len();
            let fits = args.iter().enumerate().all(|(j, e)| {
                let Some(want) = params.get(j).or_else(|| params.last().filter(|_| member.decl.rest.is_some())) else {
                    return false;
                };
                // A rest written as a tuple, `...handlers: [H, H]`, holds
                // each argument at its own position.
                let want = if j >= fixed {
                    match want.inner() {
                        Ty::Array(elem) => (**elem).clone(),
                        Ty::Tuple(items) => match items.get(j - fixed) {
                            Some(item) => item.clone(),
                            None => return false,
                        },
                        other => other.clone(),
                    }
                } else {
                    want.clone()
                };
                let got = self.tc_expr(e, Some(&want));
                // Past the fixed parameters an argument is one element of the
                // rest, so it is held to the element the entry's last slot is
                // an array of.
                let slot = match entry.params.get(j).filter(|_| j < fixed) {
                    Some(slot) => Some(slot.clone()),
                    None => entry.params.last().and_then(|last| match last.inner() {
                        Ty::Array(elem) if member.decl.rest.is_some() => Some((**elem).clone()),
                        Ty::Tuple(items) if member.decl.rest.is_some() => items.get(j - fixed).cloned(),
                        other => Some(other.clone()),
                    }),
                };
                let generic_fn_fits = match (got.inner(), want.inner()) {
                    (Ty::Fn(g), Ty::Fn(w))
                        if (!got.is_opt() || want.is_opt())
                            && !g.construct
                            && !w.construct =>
                    {
                        let params_ok = decided
                            || ((w.unbounded_rest() || g.required_count() <= w.positional_count())
                                && (0..g.positional_count().max(w.positional_count())).all(|k| {
                                    match (g.argument_type(k), w.argument_type(k)) {
                                        (Some(gp), Some(wp)) => {
                                            self.compatible(&wp, &gp) || self.compatible(&gp, &wp)
                                        }
                                        _ => true,
                                    }
                                }));
                        params_ok
                            && (w.ret == Ty::Void
                                || self.compatible(&g.ret, &w.ret)
                                || self.type_relation().asserted(&g.ret, &w.ret).is_some()
                                || (w.ret != Ty::Never
                                    && g.overloads.is_some_and(|set| {
                                        self.generic_sets
                                            .get(&set)
                                            .is_some_and(|ms| ms.iter().any(Option::is_some))
                                    })
                                    && self.compatible(&w.ret, &g.ret)))
                    }
                    _ => false,
                };
                let slot_fits = slot.is_some_and(|slot| {
                    self.compatible(&got, &slot)
                        || (generic_fn_fits
                            && matches!(
                                (got.inner(), slot.inner()),
                                (Ty::Fn(g), Ty::Fn(s)) if !g.construct && !s.construct
                            )
                            && self.compatible(&got, &Ty::Unknown))
                });
                (decided || self.errors.len() == clean)
                    && (self.compatible(&got, &want) || generic_fn_fits)
                    && slot_fits
            });
            self.speculative = speculative;
            self.quiet = quiet;
            fits.then_some(crate::infer::Instantiated {
                min_args: min,
                rest: member.decl.rest.is_some(),
                params,
                ret,
                predicate,
            })
        });
        self.errors.truncate(before);
        self.type_params.truncate(depth);
        self.caller_scope = prev_caller;
        inst
    }

    /// A construction against the signatures a class declares beside its
    /// constructor: `Some(true)` where one took these arguments, `Some(false)`
    /// where the class declares some and none did, which it has said, and
    /// `None` where the class declares none and the implementation is the
    /// whole of what it accepts.
    fn ctor_overloads(
        &mut self, cname: &str, flat: &[Flat<'a>], span: Span,
    ) -> Option<bool> {
        let overloads = self.a.overloads.get(&format!("{cname}.constructor"))?.clone();
        // A spread stands for however many arguments it holds, so there is no
        // count here to match a signature against.
        let args: Vec<&'a Expression<'a>> = flat
            .iter()
            .filter_map(|f| match f {
                Flat::Expr(e) => Some(*e),
                _ => None,
            })
            .collect();
        if args.len() != flat.len() {
            return None;
        }
        let (fits, got) = self.overload_fit(&args, &overloads, None, None);
        if fits.is_some() {
            return Some(true);
        }
        let shapes: Vec<String> = overloads
            .iter()
            .map(|o| {
                let ps: Vec<String> =
                    o.params.iter().map(|p| self.a.show(p).to_string()).collect();
                format!("({})", ps.join(", "))
            })
            .collect();
        let shown: Vec<String> = got.iter().map(|g| self.a.show(g).to_string()).collect();
        self.err(
            span,
            format!(
                "no overload of `new {cname}` takes ({}); it is declared as {}",
                shown.join(", "),
                shapes.join(" and ")
            ),
        );
        Some(false)
    }

    /// A call against the signatures an overload set declares.
    ///
    /// The implementation still governs what runs and its storage layout:
    /// its parameter list is the union of theirs, so a call one of these
    /// accepts is one it accepts too. What this adds is the other direction,
    /// which is the whole reason a program writes overloads: the
    /// implementation takes `(a: number | string, b?: number)` and `f(1, 2)`
    /// fits it, while no signature above it says a `number` comes with a
    /// second argument. TypeScript rejects that call and so must this.
    ///
    /// Quiet, and reported once against the call rather than per signature: a
    /// failed match is not a type error inside an argument, it is the absence
    /// of a signature for the argument list as a whole.
    fn check_overloads(&mut self, c: &'a CallExpression<'a>, name: &str, hint: Option<&Ty>) -> Option<Overload> {
        let key = self.fn_key(name)?.clone();
        self.matching_overload_set(c, name, &key, hint)
    }

    /// The same check for a member, whose overload set is filed under
    /// `Class.member`: a method's signatures say which calls it accepts
    /// exactly as a function's do.
    pub(super) fn check_overload_set(
        &mut self, c: &'a CallExpression<'a>, name: &str, key: &str, hint: Option<&Ty>,
    ) {
        let _ = self.matching_overload_set(c, name, key, hint);
    }

    /// Where a method's overloads are filed: under the class that declared
    /// them, which for an inherited method is a base of the receiver's class.
    /// A subclass calling one reached the implementation's signature alone,
    /// so `a.connect(b).connect(c)` read the union the implementation returns
    /// rather than the node the matching overload does.
    fn overload_owner(&self, cname: &str, prop: &str) -> String {
        let mut at = Some(cname.to_string());
        while let Some(name) = at {
            let key = format!("{name}.{prop}");
            if self.a.overloads.contains_key(&key) {
                return key;
            }
            at = self.a.classes.get(&name).and_then(|ci| ci.base.clone());
        }
        format!("{cname}.{prop}")
    }

    fn dts_generic_owner(&self, cname: &str, prop: &str) -> String {
        let mut at = Some(cname.to_string());
        while let Some(name) = at {
            let key = format!("{name}.{prop}");
            if self.dts_generic_members.contains_key(&key) {
                return key;
            }
            at = self.a.classes.get(&name).and_then(|ci| ci.base.clone());
        }
        format!("{cname}.{prop}")
    }

    /// Instantiate a generic `.d.ts` declaration overlaid onto a single erased
    /// JS runtime method (e.g. `PoolGroupClass.get<T>(Class): T`) so the call
    /// site recovers the instantiated return type `T`.
    fn matching_dts_generic(
        &mut self,
        c: &'a CallExpression<'a>,
        key: &str,
        sig: &FnSig,
        hint: Option<&Ty>,
    ) -> Option<Ty> {
        let members = self.dts_generic_members.get(key)?.clone();
        let flat = self.flat_args(c)?;
        if flat.iter().any(|f| matches!(f, Flat::Rest(..))) {
            return None;
        }
        let args: Vec<&'a Expression<'a>> = flat
            .iter()
            .filter_map(|f| match f {
                Flat::Expr(e) => Some(*e),
                _ => None,
            })
            .collect();
        if args.len() != flat.len() {
            return None;
        }
        let entry = Overload {
            params: sig.params.clone(),
            min_args: sig.min_args,
            rest: sig.rest,
            ret: sig.ret.clone(),
            predicate: sig.predicate.clone(),
        };
        let quiet = std::mem::replace(&mut self.quiet, true);
        let before = self.errors.len();
        let mut found = None;
        for member in &members {
            if let Some(inst) = self.generic_member_fit(c, &args, member, &entry, hint, false) {
                found = Some(inst.ret);
                break;
            }
        }
        self.errors.truncate(before);
        self.quiet = quiet;
        found
    }

    pub(super) fn matching_overload_set(
        &mut self, c: &'a CallExpression<'a>, name: &str, key: &str, hint: Option<&Ty>,
    ) -> Option<Overload> {
        let overloads = self.a.overloads.get(key)?.clone();
        let flat = self.flat_args(c)?;
        // A spread stands for however many arguments it holds, so there is no
        // count here to match a signature against.
        if flat.iter().any(|f| matches!(f, Flat::Rest(..))) {
            return None;
        }
        let args: Vec<&'a Expression<'a>> = flat
            .iter()
            .filter_map(|f| match f {
                Flat::Expr(e) => Some(*e),
                _ => None,
            })
            .collect();
        if args.len() != flat.len() {
            return None;
        }
        let members = self.generic_overloads.get(key).cloned();
        let generic = members.as_deref().map(|ms| (c, ms, hint));
        let (fits, got) = self.overload_fit(&args, &overloads, generic, Some(c));
        if let Some((index, inst)) = fits {
            let picked = match inst {
                Some(inst) => Overload {
                    params: inst.params,
                    min_args: inst.min_args,
                    rest: inst.rest,
                    ret: inst.ret,
                    predicate: inst.predicate,
                },
                None => overloads[index].clone(),
            };
            if let Some(predicate) = &picked.predicate {
                self.call_predicates.insert((self.scope, c.node_id()), predicate.clone());
            }
            return Some(picked);
        }
        if got.iter().any(|g| matches!(g.inner(), Ty::Error)) {
            return None;
        }
        let shapes: Vec<String> = overloads
            .iter()
            .map(|o| {
                let ps: Vec<String> =
                    o.params.iter().map(|p| self.a.show(p).to_string()).collect();
                format!("({})", ps.join(", "))
            })
            .collect();
        let shown: Vec<String> = got.iter().map(|g| self.a.show(g).to_string()).collect();
        self.err(
            c.span,
            format!(
                "no overload of `{name}` takes ({}); it is declared as {}",
                shown.join(", "),
                shapes.join(" and ")
            ),
        );
        None
    }

    /// Whether a call matches one of the signatures a function type declares.
    ///
    /// Reported once against the call rather than per signature: a failed match
    /// is not a type error inside an argument, it is the absence of a signature
    /// for the argument list as a whole. That is the same shape
    /// `check_overload_set` has for a named set, and the same `overload_fit`
    /// decides it.
    /// Which signature of the set the call matched, `Ok(None)` where nothing
    /// here can tell, and `Err` where none did and it has said so.
    fn overload_call_fits(
        &mut self,
        c: &'a CallExpression<'a>,
        set: u32,
        hint: Option<&Ty>,
    ) -> Result<Option<(usize, Option<crate::infer::Instantiated>)>, ()> {
        let Some(overloads) = self.a.fn_sets.get(set as usize).cloned() else {
            return Ok(None);
        };
        let Some(flat) = self.flat_args(c) else { return Ok(None) };
        // A spread stands for however many arguments it holds, so there is no
        // count here to match a signature against.
        if flat.iter().any(|f| matches!(f, Flat::Rest(..))) {
            return Ok(None);
        }
        let args: Vec<&'a Expression<'a>> = flat
            .iter()
            .filter_map(|f| match f {
                Flat::Expr(e) => Some(*e),
                _ => None,
            })
            .collect();
        if args.len() != flat.len() {
            return Ok(None);
        }
        let errors_before = self.errors.len();
        let members = self.generic_sets.get(&set).cloned();
        let generic = members.as_deref().map(|ms| (c, ms, hint));
        let (fits, got) = self.overload_fit(&args, &overloads, generic, Some(c));
        if let Some(i) = fits {
            return Ok(Some(i));
        }
        // An argument already refused said so where it is; no signature
        // takes it, and saying that again is the same error twice.
        if got.iter().any(|g| matches!(g.inner(), Ty::Error)) {
            return Err(());
        }
        if overloads.len() == 1 && self.errors.len() > errors_before {
            return Err(());
        }
        self.err_with(c.span, |me| {
            let shapes: Vec<String> = overloads
                .iter()
                .map(|o| {
                    let ps: Vec<String> = o.params.iter().map(|p| me.a.show(p).to_string()).collect();
                    format!("({})", ps.join(", "))
                })
                .collect();
            let shown: Vec<String> = got.iter().map(|g| me.a.show(g).to_string()).collect();
            format!(
                "no signature of this function takes ({}); it is declared as {}",
                shown.join(", "),
                shapes.join(" and ")
            )
        });
        Err(())
    }

    /// What `reduce`'s accumulator is: an explicit type argument (`reduce<U>`),
    /// an explicit annotation on the callback's first parameter (`(a: U, ...)`),
    /// or its seed's type (using the caller's contextual hint when `tsc` types
    /// the seed `any`, as Hono does with `Object.create(null)`).
    fn reduce_accumulator(
        &mut self,
        c: &'a CallExpression<'a>,
        init: &'a Expression<'a>,
        hint: Option<&Ty>,
    ) -> Ty {
        let mut explicit = None;
        if let Some(ta) = &c.type_arguments
            && let Some(first) = ta.params.first()
        {
            let t = self.resolve(first);
            if t != Ty::Error {
                explicit = Some(t);
            }
        }
        if explicit.is_none()
            && let Some(cb) = c.arguments.first().and_then(|a| a.as_expression())
        {
            let first_param = match cb.without_parentheses() {
                Expression::ArrowFunctionExpression(f) => f.params.items.first(),
                Expression::FunctionExpression(f) => f.params.items.first(),
                _ => None,
            };
            if let Some(ann) = first_param.and_then(|p| p.type_annotation.as_ref()) {
                let t = self.resolve(&ann.type_annotation);
                if t != Ty::Error {
                    explicit = Some(t);
                }
            }
        }
        let target = explicit.as_ref().or(hint);
        // In JS units, `arr.reduce((acc, x) => { acc[k] = v; return acc; }, {})`
        // uses `{}` as an untyped dictionary accumulator rather than an empty layout.
        let js_dict_seed = if target.is_none()
            && self.graph.unit(self.file).program.source_type.is_javascript()
            && matches!(init.without_parentheses(), Expression::ObjectExpression(o) if o.properties.is_empty())
            && c.arguments.first().and_then(|a| a.as_expression()).is_some_and(|cb| {
                let first_param = match cb.without_parentheses() {
                    Expression::ArrowFunctionExpression(f) => f.params.items.first(),
                    Expression::FunctionExpression(f) => f.params.items.first(),
                    _ => None,
                };
                if let Some(p) = first_param
                    && let BindingPattern::BindingIdentifier(id) = &p.pattern
                    && let Some(psym) = self.binding_sym(id)
                {
                    self.sem().nodes().iter().any(|n| {
                        matches!(
                            n.kind(),
                            oxc_ast::AstKind::AssignmentExpression(a)
                                if matches!(
                                    &a.left,
                                    AssignmentTarget::ComputedMemberExpression(cm)
                                        if matches!(
                                            cm.object.without_parentheses(),
                                            Expression::Identifier(oid) if self.sym_of(oid) == Some(psym)
                                        )
                                )
                        )
                    })
                } else {
                    false
                }
            }) {
            Some(Ty::Dict(Arc::new(Ty::Any)))
        } else {
            None
        };
        let target = target.or(js_dict_seed.as_ref());
        let seed = self.tc_expr(init, target);
        if let Some(want) = explicit {
            if seed != want && self.compatible(&seed, &want) {
                return want;
            }
            return seed;
        }
        match hint {
            Some(want)
                if seed != *want
                    && !matches!(want.inner(), Ty::Unknown | Ty::Any)
                    && self.checked_type(init.node_id()).is_some_and(|t| self.checked_is_any(t))
                    && self.compatible(&seed, want) =>
            {
                want.clone()
            }
            _ => seed,
        }
    }

    /// A pending return is a dependency, never a final `void` answer.
    pub(super) fn inferred_call_result(&mut self, sig: &FnSig) -> Ty {
        // The function or member whose return type is being inferred calling
        // itself says nothing about what it answers: waiting on it would wait
        // forever, and `join_returns` treats `never` as bottom without widening
        // valued returns with `undefined`.
        if self.inferring_member.as_deref() == Some(sig.ll_name.as_str()) {
            return Ty::Never;
        }
        if self.pending_member_returns.contains(&sig.ll_name) {
            self.member_read_pending = true;
            Ty::Error
        } else { sig.call_result() }
    }

    pub(super) fn tc_sig_call(&mut self, c: &'a CallExpression<'a>, sig: &FnSig, what: &str) -> Ty {
        if let Some(predicate) = &sig.predicate {
            self.call_predicates.insert((self.scope, c.node_id()), predicate.clone());
        }
        self.tc_call_args_rest(c, &sig.params, sig.min_args, sig.rest, what);
        self.inferred_call_result(sig)
    }

    /// A call checked against a parameter list whose last entry may be a rest.
    ///
    /// Shared with the function *type* rather than written twice: a lambda and
    /// a `(...paths: string[]) => string` annotation pack their arguments the
    /// same way, and the two disagreeing is how `f("x", "y")` through a
    /// function-typed slot read the second argument against `string[]`.
    /// The parameters a call through `callee` is checked against: the entry's
    /// own, and past them what the bound of the type parameter `callee` was
    /// declared as takes. `tsc` checks a generic body against the bound, and
    /// JavaScript hands a function the arguments it has no parameter for and
    /// runs them, which the lowering does and then drops them. So
    /// `new processorCtor(options)` over a class whose constructor takes
    /// nothing is the call `tsc` accepted.
    fn through_bound(&mut self, callee: &'a Expression<'a>, entry: &crate::ty::FnTy) -> (Vec<Ty>, bool) {
        let own = (entry.params.clone(), entry.rest);
        if entry.rest {
            return own;
        }
        let Some(bound) = self.declared_bound(callee) else { return own };
        let Ty::Fn(b) = bound.inner() else { return own };
        if b.construct != entry.construct || (b.params.len() <= entry.params.len() && !b.rest) {
            return own;
        }
        let mut params = entry.params.clone();
        params.extend(b.params.iter().skip(entry.params.len()).cloned());
        (params, b.rest)
    }

    pub(super) fn tc_call_args_rest(
        &mut self,
        c: &'a CallExpression<'a>,
        sig_params: &[Ty],
        sig_min_args: usize,
        sig_rest: bool,
        what: &str,
    ) {
        self.tc_arguments(&c.arguments, c.span,
            ArgumentTypes { params: sig_params, min_args: sig_min_args, rest: sig_rest }, what);
    }

    fn tc_arguments(
        &mut self,
        arguments: &'a oxc_allocator::Vec<'a, Argument<'a>>,
        span: Span,
        sig: ArgumentTypes<'_>,
        what: &str,
    ) {
        self.tc_arguments_with_abi(arguments, span, sig, None, what);
    }

    fn tc_arguments_with_abi(
        &mut self, arguments: &'a oxc_allocator::Vec<'a, Argument<'a>>, span: Span,
        sig: ArgumentTypes<'_>, abi: Option<ArgumentTypes<'_>>, what: &str,
    ) {
        let fixed = sig.fixed_count();
        let Some(flat) = self.flat_arguments(arguments, span) else { return };
        let unknown_len = flat.iter().any(|f| matches!(f, Flat::Rest(..)));
        let is_js = self.graph.unit(self.file).program.source_type.is_javascript();
        let dynamic_spread = flat.iter().any(|f| {
            matches!(f, Flat::Rest(_, ty, _) if is_js || matches!(ty.peel_opt(), Ty::Any))
        });
        let n: usize = flat.iter().map(|f| match f {
            Flat::Rest(_, _, minimum) => *minimum,
            _ => 1,
        }).sum();
        let rest_sum = sig.rest_type().and_then(|rest| {
            let Ty::Sum(u) = rest.inner() else { return None };
            let members = self.a.sums.get(*u as usize)?.members.clone();
            (!members.is_empty() && members.iter().all(|m| matches!(m.inner(), Ty::Tuple(_) | Ty::Array(_))))
                .then_some((rest.clone(), members))
        });
        if let Some((rest_ty, sum_members)) = rest_sum {
            let rest_member_takes = |m: &Ty, k: usize| -> bool {
                k >= m.minimum_len()
                    && match m.peel_opt() {
                        Ty::Tuple(parts) => k <= parts.len(),
                        _ => true,
                    }
            };
            let rest_member_elem = |m: &Ty, j: usize| -> Option<Ty> {
                match m.peel_opt() {
                    Ty::Tuple(parts) => parts.get(j).cloned(),
                    Ty::OpenTuple(o) => Some(o.head.get(j).unwrap_or(&o.rest).clone()),
                    _ => match m.inner() {
                        Ty::Array(e) => Some((**e).clone()),
                        _ => None,
                    },
                }
            };
            let sum_min_rest = sum_members.iter().map(Ty::minimum_len).min().unwrap_or(0);
            let min = if sum_min_rest == 0 { sig.required_count() } else { sig.required_count().max(fixed + sum_min_rest) };
            let sum_max = sum_members
                .iter()
                .map(|m| match m.peel_opt() {
                    Ty::Tuple(parts) => Some(parts.len()),
                    _ => None,
                })
                .try_fold(0usize, |acc, v| v.map(|x| acc.max(x)))
                .map(|m| fixed + m);
            let mut arity_errored = false;
            if n < min && !dynamic_spread {
                self.err(span, format!("{what} expects at least {min} argument(s), got {n}"));
                arity_errored = true;
            } else if !unknown_len
                && let Some(max) = sum_max
                && n > max
                && !self.cast_arity.is_some_and(|cast| n <= cast)
            {
                let want = if min == max { max.to_string() } else { format!("{min}..{max}") };
                self.err(span, format!("{what} expects {want} argument(s), got {n}"));
                arity_errored = true;
            }
            let fixed_end = fixed.min(flat.len());
            for (i, arg) in flat[..fixed_end].iter().enumerate() {
                let want = sig.argument_type(i).cloned();
                let got = match arg {
                    Flat::Expr(e) => {
                        let got = self.tc_expr(e, want.as_ref());
                        if let Some(want) = &want { self.check_assign(e.span(), &got, want); }
                        got
                    }
                    Flat::Spread(sp, ty) => {
                        if let Some(want) = &want { self.check_assign(*sp, ty, want); }
                        ty.clone()
                    }
                    Flat::Rest(sp, ty, _) => {
                        if is_js || matches!(ty.peel_opt(), Ty::Any) {
                            for j in i..fixed {
                                if let Some(w) = sig.argument_type(j) {
                                    if matches!(ty.inner(), Ty::Any | Ty::Unknown) {
                                        self.compatible(ty, w);
                                    } else {
                                        self.check_assign(*sp, ty, w);
                                    }
                                }
                                if let Some(expected) = abi.as_ref().and_then(|abi| abi.argument_type(j)) {
                                    self.compatible(ty, expected);
                                }
                            }
                        } else {
                            self.err(*sp, "a spread argument must either have a tuple type or be passed to a rest parameter");
                        }
                        ty.clone()
                    }
                };
                if let Some(expected) = abi.as_ref().and_then(|abi| abi.argument_type(i)) {
                    self.compatible(&got, expected);
                }
            }
            let rest_flat = &flat[fixed_end..];
            if !rest_flat.is_empty() {
                if !unknown_len {
                    let k = rest_flat.len();
                    let candidates: Vec<&Ty> = sum_members.iter().filter(|m| rest_member_takes(m, k)).collect();
                    if candidates.is_empty() {
                        if !arity_errored {
                            self.err(span, format!("{what} has no rest signature taking {n} argument(s)"));
                        }
                        for arg in rest_flat {
                            if let Flat::Expr(e) = arg {
                                self.tc_expr(e, None);
                            }
                        }
                    } else {
                        let chosen = if candidates.len() == 1 {
                            candidates[0].clone()
                        } else {
                            let quiet = std::mem::replace(&mut self.quiet, true);
                            let prev_q = self.quiet_errors;
                            let prev_e = self.errors.len();
                            let mut hit = None;
                            for cand in &candidates {
                                let q_before = self.quiet_errors;
                                let ok = rest_flat.iter().enumerate().all(|(j, arg)| {
                                    let Some(want) = rest_member_elem(cand, j) else { return false };
                                    match arg {
                                        Flat::Expr(e) => {
                                            let got = self.tc_expr(e, Some(&want));
                                            self.quiet_errors == q_before && self.compatible(&got, &want)
                                        }
                                        Flat::Spread(_, ty) => self.compatible(ty, &want),
                                        Flat::Rest(..) => false,
                                    }
                                });
                                if ok && self.quiet_errors == q_before {
                                    hit = Some((*cand).clone());
                                    break;
                                }
                            }
                            self.quiet = quiet;
                            self.quiet_errors = prev_q;
                            self.errors.truncate(prev_e);
                            hit.unwrap_or_else(|| candidates[0].clone())
                        };
                        let _ = self.compatible(&chosen, &rest_ty);
                        for (j, arg) in rest_flat.iter().enumerate() {
                            let want = rest_member_elem(&chosen, j);
                            let got = match arg {
                                Flat::Expr(e) => {
                                    let got = self.tc_expr(e, want.as_ref());
                                    if let Some(want) = &want { self.check_assign(e.span(), &got, want); }
                                    got
                                }
                                Flat::Spread(sp, ty) => {
                                    if let Some(want) = &want { self.check_assign(*sp, ty, want); }
                                    ty.clone()
                                }
                                Flat::Rest(_, ty, _) => ty.clone(),
                            };
                            if let Some(expected) = abi.as_ref().and_then(|abi| abi.argument_type(fixed + j)) {
                                self.compatible(&got, expected);
                            }
                        }
                    }
                } else {
                    let forwarded = rest_flat.len() == 1
                        && matches!(arguments.last(), Some(Argument::SpreadElement(_)))
                        && if let Some(Argument::SpreadElement(sp)) = arguments.last() {
                            let spread_ty = self.ty_at(sp.argument.node_id());
                            self.compatible(&spread_ty, &rest_ty)
                        } else {
                            false
                        };
                    if !forwarded {
                        let array_arm = sum_members
                            .iter()
                            .find(|m| matches!(m.inner(), Ty::Array(_)))
                            .cloned();
                        for (j, arg) in rest_flat.iter().enumerate() {
                            let want = array_arm.as_ref().and_then(|m| rest_member_elem(m, j));
                            match arg {
                                Flat::Expr(e) => {
                                    let got = self.tc_expr(e, want.as_ref());
                                    if let Some(want) = &want { self.check_assign(e.span(), &got, want); }
                                }
                                Flat::Spread(sp, ty) | Flat::Rest(sp, ty, _) => {
                                    if let Some(want) = &want {
                                        self.check_assign(*sp, ty, want);
                                    } else if !dynamic_spread {
                                        self.err(*sp, "a spread argument must either have a tuple type or be passed to a rest parameter");
                                    }
                                }
                            }
                        }
                    }
                }
            }
            return;
        }
        let min = sig.required_count();
        if n < min && !dynamic_spread {
            self.err(span, format!("{what} expects at least {min} argument(s), got {n}"));
        } else if !unknown_len
            && let Some(max) = sig.maximum_count()
            && n > max
            && !self.cast_arity.is_some_and(|cast| n <= cast)
        {
            let want = if min == max { max.to_string() } else { format!("{min}..{max}") };
            self.err(span, format!("{what} expects {want} argument(s), got {n}"));
        }
        for (i, arg) in flat.iter().enumerate() {
            let want = sig.argument_type(i).cloned();
            let got = match arg {
                Flat::Expr(e) => {
                    let got = self.tc_expr(e, want.as_ref());
                    if let Some(want) = &want { self.check_assign(e.span(), &got, want); }
                    got
                }
                Flat::Spread(span, ty) => {
                    if let Some(want) = &want { self.check_assign(*span, ty, want); }
                    ty.clone()
                }
                Flat::Rest(span, ty, _) => {
                    if !sig.rest || i < fixed {
                        if is_js || matches!(ty.peel_opt(), Ty::Any) {
                            for j in i..fixed {
                                if let Some(w) = sig.argument_type(j) {
                                    if matches!(ty.inner(), Ty::Any | Ty::Unknown) {
                                        self.compatible(ty, w);
                                    } else {
                                        self.check_assign(*span, ty, w);
                                    }
                                }
                                if let Some(expected) = abi.as_ref().and_then(|abi| abi.argument_type(j)) {
                                    self.compatible(ty, expected);
                                }
                            }
                            if sig.rest
                                && let Some(w) = sig.argument_type(fixed)
                            {
                                if matches!(ty.inner(), Ty::Any | Ty::Unknown) {
                                    self.compatible(ty, w);
                                } else {
                                    self.check_assign(*span, ty, w);
                                }
                            }
                        } else {
                            self.err(*span, "a spread argument must either have a tuple type or be passed to a rest parameter");
                        }
                    } else if let Some(want) = &want {
                        self.check_assign(*span, ty, want);
                    }
                    ty.clone()
                }
            };
            if let Some(expected) = abi.as_ref().and_then(|abi| abi.argument_type(i)) {
                self.compatible(&got, expected);
            }
        }
    }

    /// `taskGroup<T>(async (group) => { ... })`.
    ///
    /// One type parameter and a fixed shape. The body answers with the group's
    /// results, which is what `collect` produces, so there is no second type
    /// parameter for a body that answers with something else: that would be a
    /// wrong answer waiting to happen rather than a feature, and it is a
    /// compile error naming itself instead.
    fn tc_task_group(&mut self, c: &'a CallExpression<'a>) -> Ty {
        let elem = match &c.type_arguments {
            Some(a) if !a.params.is_empty() => self.resolve(&a.params[0]),
            _ => {
                self.err(
                    c.span,
                    "`taskGroup` needs its element type written out, as `taskGroup<number>(...)`: nothing here infers it from the body",
                );
                Ty::Error
            }
        };
        let results = Ty::Array(Arc::new(elem.clone()));
        let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(
            vec![Ty::Group(Arc::new(elem))],
            Ty::Promise(Arc::new(results.clone())),
        )));
        match c.arguments.first().and_then(|a| a.as_expression()) {
            Some(e) => {
                let got = self.tc_expr(e, Some(&want));
                self.check_assign(e.span(), &got, &want);
            }
            None => self.err(c.span, "`taskGroup` needs a body"),
        }
        if c.arguments.len() > 1 {
            self.err(c.span, "`taskGroup` takes one argument");
        }
        Ty::Promise(Arc::new(results))
    }

    /// A spread argument to a table member or a module function: it stands for
    /// however many arguments it holds, which only a variadic callee takes,
    /// and what it holds is what the repeated last parameter is, which a `_`
    /// leaves to the lowering. Typed whatever the callee, or the builder finds
    /// an expression nobody typed.
    pub(super) fn tc_spread_arg(&mut self, sp: &'a SpreadElement<'a>, variadic: bool, want: &Ty) {
        let t = self.tc_expr(&sp.argument, None);
        if !variadic {
            if !matches!(t.inner(), Ty::Tuple(_)) {
                self.err(sp.span, "a spread argument must either have a tuple type or be passed to a rest parameter");
            }
            return;
        }
        let checked = *want != Ty::Void;
        if let Ty::Tuple(parts) = t.inner() {
            if checked {
                for part in parts.iter() {
                    self.check_assign(sp.span, part, want);
                }
            }
        } else {
            let e = self.spread_arg(sp, &t);
            if checked {
                self.check_assign(sp.span, &e, want);
            }
        }
    }

    /// A tuple is an array to node, so its methods are an array's, called on
    /// a copy of its positions: the copy is what `tuple_array` already makes
    /// where an array is wanted. The ones that write the receiver cannot go
    /// through a copy, and a tuple's positions are laid out at their own
    /// types rather than as a payload an array's methods could write.
    fn tuple_receiver(
        &mut self,
        c: &'a CallExpression<'a>,
        m: &'a StaticMemberExpression<'a>,
        items: &crate::ty::TupleTy,
        prop: &str,
    ) -> Option<Ty> {
        // An uninhabited `[never]` tuple (e.g. `NonEmptyArray<never>` after
        // `...never[]` was stripped) is unreachable at runtime and may use
        // array mutators through `tuple_receivers`.
        let uninhabited = !items.is_empty() && items.iter().all(|t| *t == Ty::Never);
        if !uninhabited
            && matches!(prop, "push" | "pop" | "shift" | "unshift" | "splice" | "sort" | "reverse" | "fill" | "copyWithin")
        {
            self.err(
                m.span,
                format!("`{prop}` on a tuple is not supported: it writes the tuple in place, and a tuple's positions are laid out at their own types rather than as an array's elements"),
            );
            return None;
        }
        let elem = if items.is_empty() { Some(Ty::Never) } else { self.join_types(items.iter().cloned().collect()) };
        let Some(elem) = elem else {
            self.err(m.span, format!("the positions of this tuple have no one type `{prop}` can read them as"));
            return None;
        };
        let array = Ty::Array(Arc::new(elem));
        self.a.tuple_receivers.insert(c.node_id(), array.clone());
        Some(array)
    }

    /// `controller.abort(reason)` and `signal.throwIfAborted()`.
    ///
    /// `abort` takes its reason rather than defaulting one. Node's default is
    /// a `DOMException` whose message reads "This operation was aborted" and
    /// bun's reads "The operation was aborted." -- there is no default this
    /// compiler could pick that agrees with both engines, and picking a third
    /// would be a divergence from each of them rather than a feature.
    fn tc_abort_method(
        &mut self,
        recv: &Ty,
        prop: &str,
        c: &'a CallExpression<'a>,
        span: Span,
    ) -> Ty {
        match (recv, prop) {
            (Ty::Controller, "abort") => {
                // No reason is node's `AbortError`, built in the runtime.
                let want = Ty::Class("Error".into());
                if let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) {
                    let got = self.tc_expr(e, Some(&want));
                    self.check_assign(e.span(), &got, &want);
                }
                Ty::Void
            }
            (Ty::Signal, "throwIfAborted") => {
                if !c.arguments.is_empty() {
                    self.err(span, "`throwIfAborted` takes no arguments");
                }
                Ty::Void
            }
            _ => {
                self.err(span, crate::api::receiver_refusal(recv, prop).unwrap_or_else(
                    || format!("`{}` has no method `{prop}`", self.a.show(recv))));
                Ty::Error
            }
        }
    }

    /// The arguments a call passes once a tuple spread is written out. A tuple
    /// has a length this compiler knows, so spreading one keeps the call the
    /// fixed-arity call it was; an array does not, and names itself instead of
    /// becoming a variadic ABI.
    pub(super) fn flat_args(&mut self, c: &'a CallExpression<'a>) -> Option<Vec<Flat<'a>>> {
        self.flat_arguments(&c.arguments, c.span)
    }

    /// The same flattening for a `new`, whose arguments are the same list.
    pub(super) fn flat_arguments(
        &mut self,
        arguments: &'a oxc_allocator::Vec<'a, Argument<'a>>,
        span: Span,
    ) -> Option<Vec<Flat<'a>>> {
        let c_span = span;
        let mut out = Vec::new();
        for arg in arguments {
            match arg {
                Argument::SpreadElement(sp) => {
                    let t = self.tc_expr(&sp.argument, None);
                    match t.inner() {
                        Ty::Tuple(es) => {
                            for e in es {
                                out.push(Flat::Spread(sp.span, e.clone()));
                            }
                        }
                        // An array has no length here, so it can only be a
                        // call where a rest parameter takes however many
                        // there turn out to be. `tc_sig_call` is what knows
                        // whether this landed in one.
                        _ => {
                            let e = self.spread_arg(sp, &t);
                            if matches!(e, Ty::Error) {
                                return None;
                            }
                            out.push(Flat::Rest(sp.span, e, t.minimum_len()));
                        }
                    }
                }
                other => match other.as_expression() {
                    Some(e) => out.push(Flat::Expr(e)),
                    None => {
                        self.err(c_span, "this argument form is outside the supported subset");
                        return None;
                    }
                },
            }
        }
        Some(out)
    }

    /// `least` is the fewest arguments the callee accepts, which is not always
    /// `params.len()`: a parameter with a default or a `?` may be left off. A
    /// caller that has no signature to read it from passes the full count,
    /// which is what an exact check was.
    fn tc_call_args_min(
        &mut self,
        c: &'a CallExpression<'a>,
        params: &[Ty],
        least: usize,
        ret: Ty,
        what: &str,
    ) -> Ty {
        // A spread stands for the arguments it holds, which the flattening
        // the rest of the calls take counts: a tuple's elements one each.
        if c.arguments.iter().any(|a| matches!(a, Argument::SpreadElement(_))) {
            self.tc_call_args_rest(c, params, least, false, what);
            return ret;
        }
        let n = c.arguments.len();
        if n < least || (n > params.len() && !self.cast_arity.is_some_and(|cast| n <= cast)) {
            let bound = if least == params.len() {
                format!("{}", params.len())
            } else {
                format!("{least}..{}", params.len())
            };
            self.err(
                c.span,
                format!("{what} expects {bound} argument(s), got {}", c.arguments.len()),
            );
        }
        for (i, arg) in c.arguments.iter().enumerate() {
            let Some(e) = arg.as_expression() else {
                self.err(c.span, "spread arguments are not supported");
                continue;
            };
            match params.get(i) {
                Some(want) => {
                    let got = self.tc_expr(e, Some(want));
                    self.check_assign(e.span(), &got, want);
                }
                // Past what the callee takes, where a cast allowed it: typed
                // for its own sake, since it is evaluated and handed to nothing.
                None => {
                    self.tc_expr(e, None);
                }
            }
        }
        ret
    }
}

/// What a caller of this signature gets back.
///
/// The body returns `T` and the caller gets `Promise<T>`. Doing it here rather
/// than at each kind of call site is what makes an `async` method behave like
/// an `async` function, which it did not.
/// Which framing a `CompressionStream`'s format names, in the order
/// `runtime/zlib.h` numbers them.
///
/// The three the standard has, and node has no fourth. `None` is a format
/// written as anything else, which is the compile error rather than a throw:
/// what class the stream is has to be settled here, the runtime being handed a
/// number rather than a name. Read off the expression rather than its type
/// for the reason every written-out option here is: a literal in a position
/// that wants a `string` has already widened by the time the type is asked.
pub fn compression_format(e: &Expression<'_>) -> Option<i64> {
    match written_name(e)?.as_str() {
        "deflate" => Some(0),
        "gzip" => Some(1),
        "deflate-raw" => Some(2),
        _ => None,
    }
}

/// How a computed member's name is written in a message.
///
/// A well-known symbol keeps the spelling the specification gives it, and
/// anything else is the name the program wrote, which is already what a reader
/// sees in the source.
pub fn shown_key(name: &str) -> String {
    if name.starts_with("@@") && !name.starts_with("@@unique:") {
        return crate::infer::symbol_spelling(name);
    }
    name.to_string()
}


/// The string a literal writes for a given property, when it writes one
/// directly. This is how an object literal says which member of a union it is.
/// The Streams Standard's remaining constructors, each with what it is waiting
/// on rather than a shrug.
///
/// Declaring the whole surface is what makes a gap countable, and the two
/// queuing strategies are the case that would otherwise be silently wrong: a
/// program writing `new CountQueuingStrategy({ highWaterMark: 4 })` and being
/// told the class is unknown learns nothing about `{ highWaterMark: 4 }` being
/// the thing to write instead.
fn stream_not_built(name: &str) -> Option<&'static str> {
    Some(match name {
        "ReadableStreamBYOBReader" | "ReadableByteStreamController"
        | "ReadableStreamBYOBRequest" => {
            "the BYOB reader is not built yet: `read(view)` answers a view over the caller's own buffer, which is the aliasing question `subarray` also waits on"
        }
        "CountQueuingStrategy" => {
            "`CountQueuingStrategy` is not built yet; write the strategy out as `{ highWaterMark: n }`, which is what a chunk counting as one already means here"
        }
        "ByteLengthQueuingStrategy" => {
            "`ByteLengthQueuingStrategy` is not built yet: a chunk counts as one here, and counting its bytes instead is the `size` a strategy would carry"
        }
        _ => return None,
    })
}

/// `Intl.NumberFormat` and the rest in a *type* position.
///
/// TypeScript declares these as interfaces inside an `Intl` namespace, so a
/// program annotating one writes the same dotted name it constructs. Nothing
/// else resolves it: `Intl` is a global rather than a module, so there is no
/// namespace symbol to look the right half up in.
///
/// `Segmenter` and `Segments` are not here and are refused by name. Both carry
/// the granularity in the type, a word segment having a field the other two do
/// not, so neither name stands for one type.
pub(super) fn intl_type(name: &str) -> Option<Ty> {
    Some(match name {
        "Locale" => Ty::Locale,
        "NumberFormat" => Ty::NumberFormat,
        "DateTimeFormat" => Ty::DateTimeFormat,
        "DurationFormat" => Ty::DurationFormat,
        "Collator" => Ty::Collator,
        "PluralRules" => Ty::PluralRules,
        "ListFormat" => Ty::ListFormat,
        "RelativeTimeFormat" => Ty::RelativeFormat,
        "DisplayNames" => Ty::DisplayNames,
        "UnicodeBCP47LocaleIdentifier" | "BCP47LanguageTag" => Ty::Str,
        _ => return None,
    })
}

/// Why one of the two that are not in `intl_type` is refused.
pub(super) fn no_such_intl_type(name: &str) -> String {
    match name {
        "Segmenter" | "Segments" => format!(
            "`Intl.{name}` carries its granularity in the type here, a word segment \
             having an `isWordLike` the other two do not, so the bare name stands for \
             no one type; let the construction give it its type instead"
        ),
        _ => format!("`Intl.{name}` is not a type this build has"),
    }
}

/// What a `new` on a dotted name nothing resolves is told.
///
/// The builder's own phrasing, said one pass earlier: this is reached where
/// the name is neither a surface the table holds nor a module anything
/// imported, and the builder is only reached where the typecheck found nothing
/// else to say.
pub(super) fn no_such_class(dotted: &str) -> String {
    format!("unknown class `{dotted}`")
}

/// An expression with its parentheses taken off.
///
/// Only the arms that read an argument as it is written need this. Everything
/// else forwards through `ParenthesizedExpression` on its way to the value, so
/// the brackets never reach it.
fn unparen<'a>(mut e: &'a Expression<'a>) -> &'a Expression<'a> {
    while let Expression::ParenthesizedExpression(p) = e {
        e = &p.expression;
    }
    e
}

/// What a call answers under the overload it matched. An overload's return
/// is recorded as written and unwrapped where the declaration is `async`,
/// the way a signature's own is, so it is wrapped here as `call_result`
/// wraps the signature's: `async test(): Promise<void>;` matched answers
/// the promise, and an `await` on it waits.
fn overload_result(sig: &FnSig, picked: &Overload) -> Ty {
    if sig.is_async && !sig.is_generator && !matches!(picked.ret, Ty::Promise(_)) {
        Ty::Promise(Arc::new(picked.ret.clone()))
    } else {
        picked.ret.clone()
    }
}

/// The member under a callee's `!` or `as`, with parentheses and `satisfies`
/// around either, and the type the outermost `as` names.
pub(crate) fn asserted_member<'b, 'a>(
    callee: &'b Expression<'a>,
) -> Option<(&'b StaticMemberExpression<'a>, Option<&'b TSType<'a>>)> {
    let mut e = callee;
    let mut asserted = false;
    let mut cast = None;
    loop {
        e = match e {
            Expression::ParenthesizedExpression(p) => &p.expression,
            Expression::TSSatisfiesExpression(s) => &s.expression,
            Expression::TSNonNullExpression(n) => {
                asserted = true;
                &n.expression
            }
            Expression::TSAsExpression(a) => {
                asserted = true;
                cast = cast.or(Some(&a.type_annotation));
                &a.expression
            }
            Expression::StaticMemberExpression(m) if asserted => return Some((m, cast)),
            _ => return None,
        };
    }
}

/// The indexed member under a callee's `!` or `as`: `c["m"]!` and `(c[k] as F)`.
pub(crate) fn asserted_keyed<'b, 'a>(
    callee: &'b Expression<'a>,
) -> Option<(&'b ComputedMemberExpression<'a>, Option<&'b TSType<'a>>)> {
    let mut e = callee;
    let mut asserted = false;
    let mut cast = None;
    loop {
        e = match e {
            Expression::ParenthesizedExpression(p) => &p.expression,
            Expression::TSSatisfiesExpression(s) => &s.expression,
            Expression::TSNonNullExpression(n) => {
                asserted = true;
                &n.expression
            }
            Expression::TSAsExpression(a) => {
                asserted = true;
                cast = cast.or(Some(&a.type_annotation));
                &a.expression
            }
            Expression::ComputedMemberExpression(m) if asserted => return Some((m, cast)),
            _ => return None,
        };
    }
}

/// Whether a receiver written to `call` or `apply` is the object the method
/// was read off: the same name, or `this` both times. Anything else may be a
/// different object, or evaluate to one.
pub(crate) fn same_receiver(object: &Expression<'_>, recv: &Expression<'_>) -> bool {
    match (object.without_parentheses(), recv.without_parentheses()) {
        (Expression::Identifier(a), Expression::Identifier(b)) => a.name == b.name,
        (Expression::ThisExpression(_), Expression::ThisExpression(_)) => true,
        _ => false,
    }
}

/// What a `flatMap` callback is expected to answer, which `tsc` writes
/// `U | readonly U[]`: the list of `U` where the callback answers a list it
/// writes out, and nothing said where it answers anything else, a single
/// expected type being wrong for one of the two.
fn flat_map_answer(cb: &Expression<'_>, want: Option<Ty>) -> Ty {
    let Some(want) = want else { return Ty::Never };
    let answers_list = match cb.without_parentheses() {
        Expression::ArrowFunctionExpression(a) => match &a.body {
            ArrowFunctionBody::FunctionBody(b) => returns_list(&b.statements),
            other => other.as_expression().is_some_and(|e| matches!(e.without_parentheses(), Expression::ArrayExpression(_))),
        },
        Expression::FunctionExpression(f) => f.body.as_ref().is_some_and(|b| returns_list(&b.statements)),
        _ => false,
    };
    if answers_list { Ty::Array(Arc::new(want)) } else { Ty::Never }
}

fn returns_list(stmts: &[Statement<'_>]) -> bool {
    stmts.iter().any(|s| matches!(s, Statement::ReturnStatement(r)
        if r.argument.as_ref().is_some_and(|e| matches!(e.without_parentheses(), Expression::ArrayExpression(_)))))
}
