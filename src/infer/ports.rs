//! What crosses a port, read off the annotation each end's `message` listener
//! wrote.
//!
//! A member's signature is a function of its receiver and of nothing else, so
//! `postMessage`'s parameter can only come from the type of the thing it is
//! called on: `Ty::Worker` and `Ty::MessagePort` carry the pair, and this is
//! what fills it.
//!
//! **The annotations are syntax, so there is no fixpoint here.** Four things
//! constrain the pair: the two `postMessage` arguments and the two listener
//! annotations. The arguments need the checker, and the annotations do not, so
//! this runs where every file's declarations are collected and before the
//! first body is typed. That ordering is the point: the parent's
//! `postMessage` is checked against what the worker's own listener declared,
//! which is a file the parent never reads.
//!
//! A pair nothing annotated is `number` each way, which is what a
//! `postMessage` took before any of this and is still what it takes.

use super::*;
use oxc_ast::AstKind;

/// Which end of a conversation a listener was registered on.
enum End {
    /// `parentPort.on("message", ...)` in a worker's own file: what the thread
    /// that started it sends.
    Parent,
    /// `w.on("message", ...)` where the program wrote `new Worker`: what that
    /// worker sends back.
    Worker(FileId),
}

impl<'a> Infer<'a> {
    pub(super) fn ports_pass(&mut self) {
        for f in self.code.clone() {
            self.file = f;
            self.scan_ports();
        }
    }

    /// Every `message` listener in this file, filed under the worker file
    /// whose port it belongs to.
    ///
    /// Over the semantic's node list rather than a walk of its own, for the
    /// reason `fill.rs` uses one: a listener is registered wherever an
    /// expression may be, and the nodes carry the arena's lifetime so what
    /// comes back can be resolved after the scan.
    fn scan_ports(&mut self) {
        // A handle bound by `new Worker(...)` is the one shape a parent's
        // listener can be traced through: the annotation is on `w.on(...)`
        // and the file it belongs to is on the `new`. A worker held in an
        // array or handed to a function annotates nothing, and its pair stays
        // the one nothing narrowed.
        let mut handles: HashMap<SymbolId, FileId> = HashMap::default();
        let mut found: Vec<(End, &'a TSType<'a>)> = Vec::new();
        for node in self.sem().nodes().iter() {
            match node.kind() {
                AstKind::VariableDeclarator(d) => {
                    let Some(Expression::NewExpression(ne)) = &d.init else { continue };
                    // The loader is what says this is a worker rather than a
                    // class of the program's own with the same name, and it
                    // already resolved the specifier: a `None` here is any
                    // other `new`.
                    let Some(f) = self.graph.worker_entry(self.file, ne) else { continue };
                    let BindingPattern::BindingIdentifier(id) = &d.id else { continue };
                    if let Some(s) = self.binding_sym(id) {
                        handles.insert(s, f);
                    }
                }
                AstKind::CallExpression(c) => {
                    let Some(ann) = message_listener(c) else { continue };
                    let Expression::StaticMemberExpression(m) = &c.callee else { continue };
                    if let Some(end) = self.end_of(&m.object, &handles) {
                        found.push((end, ann));
                    }
                }
                _ => {}
            }
        }
        let here = self.file;
        for (end, ann) in found {
            let ty = self.resolve(ann);
            // Refused here rather than at the `postMessage`, because the
            // annotation is what decided it and a program may write one and
            // never send anything. What a listener declares is what the other
            // end has to be able to hand over.
            if !crossable(&ty) {
                let shown = self.a.show(&ty);
                self.err(
                    ann.span(),
                    format!(
                        "a `{shown}` cannot cross a port: a message is a `number` or a \
                         `string`, and anything else would have to be copied, which this \
                         compiler does not write yet"
                    ),
                );
            }
            // Recorded whichever way, so the listener the annotation is on
            // still checks against it: the build has stopped either way, and
            // two errors for one mistake is worse than one.
            let (f, slot) = match end {
                End::Parent => (here, 0),
                End::Worker(f) => (f, 1),
            };
            let entry = self.a.ports.entry(f).or_insert((None, None));
            let side = if slot == 0 { &mut entry.0 } else { &mut entry.1 };
            // The first annotation wins, which is what makes two listeners on
            // one port a redeclaration rather than a widening: they are handed
            // the same value and the second cannot make it two types.
            if side.is_none() {
                *side = Some(ty);
            }
        }
    }

    /// Which end a listener's receiver names, where it names one.
    fn end_of(
        &self,
        obj: &Expression<'a>,
        handles: &HashMap<SymbolId, FileId>,
    ) -> Option<End> {
        // `parentPort!` is how a program reads the one node types as nullable,
        // and it is the spelling every worker file has.
        let obj = match obj.without_parentheses() {
            Expression::TSNonNullExpression(e) => e.expression.without_parentheses(),
            other => other,
        };
        match obj {
            Expression::Identifier(id) => {
                let sym = self.sym_of(id)?;
                if let Some(f) = handles.get(&sym) {
                    return Some(End::Worker(*f));
                }
                match self.a.imports.get(&sym) {
                    Some((m, n)) if m == "worker_threads" && n == "parentPort" => {
                        Some(End::Parent)
                    }
                    _ => None,
                }
            }
            // `wt.parentPort`, where the module was imported whole.
            Expression::StaticMemberExpression(m) if m.property.name == "parentPort" => {
                let Expression::Identifier(ns) = &m.object else { return None };
                let sym = self.sym_of(ns)?;
                match self.a.namespaces.get(&sym) {
                    Some(Dep::Builtin("worker_threads")) => Some(End::Parent),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// Whether a value of this type may cross a port.
///
/// Two shapes today. A `number` is a word and always crossed. A `string` is
/// shared rather than copied: it is immutable, so what node's structured clone
/// would have made is a second one nothing can tell from this. Everything else
/// would have to be copied through a function the emitter does not write yet,
/// and is a compile error naming the type.
pub fn crossable(t: &Ty) -> bool {
    matches!(t.inner(), Ty::Num | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
}

/// The one module property whose type is a property of the *file* asking
/// rather than of anything at the call.
///
/// `parentPort` is the port a worker's own file reaches back through, so what
/// crosses it is that file's pair swapped. `api::property` answers from the
/// table and the table has no file, so both halves of the compiler ask this
/// first and fall through to the table for everything else. One function, so
/// the two cannot disagree about what crosses.
pub fn port_property(a: &Analysis, file: FileId, module: &str, member: &str) -> Option<Ty> {
    if module == "worker_threads" && member == "parentPort" {
        return Some(a.parent_port_ty(file).opt_with(Nullish::NULL));
    }
    None
}

/// The annotation on the first parameter of a `message` listener, where the
/// call registers one and the parameter says what it is handed.
///
/// The three spellings node has for it, and nothing else: a listener reached
/// through a variable declares its parameter where the function is written,
/// which is a place this scan does not have to find because the annotation is
/// on the function rather than on the call.
fn message_listener<'a>(c: &'a CallExpression<'a>) -> Option<&'a TSType<'a>> {
    let Expression::StaticMemberExpression(m) = &c.callee else { return None };
    if !matches!(m.property.name.as_str(), "on" | "once" | "addListener") {
        return None;
    }
    let Some(Expression::StringLiteral(name)) = c.arguments.first().and_then(|a| a.as_expression())
    else {
        return None;
    };
    if name.value != "message" {
        return None;
    }
    let cb = c.arguments.get(1).and_then(|a| a.as_expression())?;
    let first = match cb.without_parentheses() {
        Expression::ArrowFunctionExpression(f) => f.params.items.first(),
        Expression::FunctionExpression(f) => f.params.items.first(),
        _ => None,
    }?;
    Some(&first.type_annotation.as_ref()?.type_annotation)
}
