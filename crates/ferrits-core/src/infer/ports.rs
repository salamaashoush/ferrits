//! What crosses a port, read off the annotation each end's `message` listener
//! wrote, or off what is sent where no listener says.
//!
//! A member's signature is a function of its receiver and of nothing else, so
//! `postMessage`'s parameter can only come from the type of the thing it is
//! called on: `Ty::Worker` and `Ty::MessagePort` carry the pair, and this is
//! what fills it.
//!
//! **Nothing here needs a body typed, so there is no fixpoint.** Four things
//! constrain the pair: the two `postMessage` arguments and the two listener
//! annotations. The annotations are syntax and the arguments are what the
//! check stage typed, so this runs where every file's declarations are
//! collected and before the first body is typed. That ordering is the point:
//! the parent's `postMessage` is checked against what the worker's own
//! listener declared, which is a file the parent never reads.
//!
//! The pair is a typing hint and not the message's representation: a message
//! carries its own type, and the receiving end reads it as an `unknown`. A
//! side nothing annotated or sent is `Ty::UNPAIRED`.

use super::*;
use oxc_ast::AstKind;

/// Whether a `new` names `MessageChannel`.
///
/// By name, which is what every other `new` in this scan is found by: the
/// program may have a class of its own called that, and the checker refuses
/// the surface where it does.
fn is_channel(ne: &NewExpression<'_>) -> bool {
    matches!(&ne.callee, Expression::Identifier(id) if id.name == "MessageChannel")
}

/// Which end of a conversation a listener was registered on.
#[derive(Clone, PartialEq)]
enum End {
    /// `parentPort.on("message", ...)` in a worker's own file: what the thread
    /// that started it sends.
    Parent,
    /// `w.on("message", ...)` where the program wrote `new Worker`: what that
    /// worker sends back.
    Worker(FileId),
    /// `ch.port1.on("message", ...)` or `ch.port2`, where the program wrote
    /// `new MessageChannel()`. The node is that expression, which is what
    /// stands in for the file a worker's pair is keyed by; the number is which
    /// end, and what a port *hears* is what the other one sends.
    Channel(NodeId, usize),
    /// `node.port.onmessage = ...` for a node of this processor's, or
    /// `this.port` in the processor's own class: the flag says which end.
    Worklet(String, bool),
}

/// What one file's scan found: each `postMessage` with the end it was sent on,
/// and each `new Worker` on a file written at it with the `workerData` it
/// hands over, where it writes one out.
struct Scanned<'a> {
    sent: Vec<(End, &'a Expression<'a>)>,
    handed: Vec<(FileId, Option<&'a Expression<'a>>)>,
}

impl<'a> Infer<'a> {
    pub(super) fn ports_pass(&mut self) {
        self.worklet_bases();
        for f in self.code.clone() {
            self.file = f;
            self.scan_worklet_names();
        }
        let mut sends = Vec::new();
        let mut handed = Vec::new();
        for f in self.code.clone() {
            self.file = f;
            let scanned = self.scan_ports();
            sends.extend(scanned.sent.into_iter().map(|(end, arg)| (f, end, arg)));
            handed.extend(scanned.handed.into_iter().map(|(entry, value)| (f, entry, value)));
        }
        self.fill_from_sends(sends);
        self.fill_worker_data(handed);
    }

    /// What `workerData` is in a worker's own file: the type every
    /// `new Worker` naming that file hands it, where each writes one and they
    /// agree. A file some worker is started on by a value may be handed
    /// anything, and a file nothing narrows reads node's `any`.
    fn fill_worker_data(&mut self, handed: Vec<(FileId, FileId, Option<&'a Expression<'a>>)>) {
        if self.graph.workers_by_value {
            return;
        }
        let mut agreed: HashMap<FileId, Option<Ty>> = HashMap::default();
        for (from, entry, value) in handed {
            self.file = from;
            let ty = value
                .and_then(|e| self.checked_widened_union(&[e.node_id()]).map(|t| (e, t)))
                .and_then(|(e, t)| self.lower(e.span(), t).ok())
                .filter(|t| crossable(&self.a, t).is_ok() && !matches!(t, Ty::Any | Ty::Unknown));
            match agreed.get(&entry) {
                None => {
                    agreed.insert(entry, ty);
                }
                Some(seen) if *seen != ty => {
                    agreed.insert(entry, None);
                }
                Some(_) => {}
            }
        }
        for (entry, ty) in agreed {
            if let Some(ty) = ty {
                self.a.worker_data.insert(entry, ty);
            }
        }
    }

    /// The side of a conversation a listener on `end` hears, or the one a
    /// `postMessage` on it sends, which is the side the other end hears: the
    /// annotation on `port1`'s listener fills `port2`'s half, and a worklet
    /// processor hears what its node sends.
    fn slot(&mut self, end: &End, heard: bool) -> &mut Option<Ty> {
        let (entry, first) = match end {
            End::Parent => (self.a.ports.entry(self.file).or_insert((None, None)), heard),
            End::Worker(f) => (self.a.ports.entry(*f).or_insert((None, None)), !heard),
            End::Worklet(name, processor) => (self.a.worklet_ports.entry(name.clone()).or_insert((None, None)), *processor == heard),
            End::Channel(at, which) => (self.a.channels.entry(*at).or_insert((None, None)), (*which == 0) != heard),
        };
        if first { &mut entry.0 } else { &mut entry.1 }
    }

    /// A side no listener annotated carries what is sent on it, as the check
    /// stage types the arguments: a listener written with no annotation, or
    /// with a bare `MessageEvent`, reads its data at the type every send
    /// agrees on rather than as `any`. After every file's annotations,
    /// because the parent's sends must not claim a side the worker's own
    /// listener declares.
    fn fill_from_sends(&mut self, sends: Vec<(FileId, End, &'a Expression<'a>)>) {
        let mut sides: Vec<(FileId, End, Vec<&'a Expression<'a>>)> = Vec::new();
        for (f, end, arg) in sends {
            self.file = f;
            if self.slot(&end, false).is_some() {
                continue;
            }
            match sides.iter_mut().find(|(g, e, _)| *g == f && *e == end) {
                Some((_, _, args)) => args.push(arg),
                None => sides.push((f, end, vec![arg])),
            }
        }
        for (f, end, args) in sides {
            self.file = f;
            let nodes: Vec<NodeId> = args.iter().map(|a| a.node_id()).collect();
            let Some(union) = self.checked_widened_union(&nodes) else { continue };
            // A send whose type has no representation, or one that cannot
            // cross, leaves the side unpaired: `postMessage`'s own rule is
            // where that is refused, at the send.
            let Ok(ty) = self.lower(args[0].span(), union) else { continue };
            if crossable(&self.a, &ty).is_err() || matches!(ty, Ty::Any | Ty::Unknown) {
                continue;
            }
            *self.slot(&end, false) = Some(ty);
        }
    }

    /// `AudioWorkletNode` and `AudioWorkletProcessor` as the libraries declare
    /// them, by the files they are declared in: a program's own class of
    /// either name is not one.
    fn worklet_bases(&mut self) {
        for (f, scope) in self.a.class_scope.iter().enumerate() {
            let path = &self.graph.unit(f as FileId).path;
            if path.ends_with("@ferrits/audio/index.ts")
                && let Some(k) = scope.get("AudioWorkletNode")
            {
                self.a.worklet_bases.0 = Some(k.clone());
            }
            if path.ends_with("@ferrits/audio/index.ts")
                && let Some(k) = scope.get("AudioWorklet")
            {
                self.a.worklet_scope.0 = Some(k.clone());
            }
            if path.ends_with("global/audioworklet/index.ts")
                && let Some(k) = scope.get("AudioWorkletProcessor")
            {
                self.a.worklet_bases.1 = Some(k.clone());
            }
        }
        for f in self.code.clone() {
            let unit = self.graph.unit(f);
            if unit.path.ends_with("global/audioworklet/index.ts")
                && let Some(local) = unit.semantic.scoping().get_root_binding("port".into())
            {
                self.a.worklet_scope.1 = Some(SymbolId::from_usize(local.index() + unit.sym_base));
            }
        }
    }

    fn worklet_side(&self, class: &str) -> Option<bool> {
        let (node, processor) = &self.a.worklet_bases;
        if node.as_deref().is_some_and(|n| Infer::derives_from(&self.a, class, n)) {
            return Some(false);
        }
        if processor.as_deref().is_some_and(|p| Infer::derives_from(&self.a, class, p)) {
            return Some(true);
        }
        None
    }

    /// Which processor names each class's instances talk to, before any
    /// listener is read: a class may be registered in a file other than the
    /// one whose listener names it.
    fn scan_worklet_names(&mut self) {
        let mut named: Vec<(String, String)> = Vec::new();
        for node in self.sem().nodes().iter() {
            match node.kind() {
                AstKind::CallExpression(c) => {
                    let Expression::Identifier(callee) = &c.callee else { continue };
                    if callee.name != "registerProcessor" || self.sym_of(callee).is_some() {
                        continue;
                    }
                    let Some(Expression::StringLiteral(name)) = c.arguments.first().and_then(|a| a.as_expression())
                    else {
                        continue;
                    };
                    let Some(class) = c.arguments.get(1).and_then(|a| a.as_expression()).and_then(|e| self.class_value(e))
                    else {
                        continue;
                    };
                    named.push((class, name.value.to_string()));
                }
                AstKind::Class(class) => {
                    let Some(id) = &class.id else { continue };
                    let Some(key) = self.a.class_scope.get(self.file as usize).and_then(|s| s.get(id.name.as_str())).cloned()
                    else {
                        continue;
                    };
                    if self.worklet_side(&key) != Some(false) {
                        continue;
                    }
                    if let Some(name) = super_name(class) {
                        named.push((key, name));
                    }
                }
                _ => {}
            }
        }
        for (class, name) in named {
            let names = self.a.worklet_class_names.entry(class).or_default();
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }

    /// Every `message` listener in this file, filed under the worker file
    /// whose port it belongs to.
    ///
    /// Over the semantic's node list rather than a walk of its own, for the
    /// reason `fill.rs` uses one: a listener is registered wherever an
    /// expression may be, and the nodes carry the arena's lifetime so what
    /// comes back can be resolved after the scan.
    fn scan_ports(&mut self) -> Scanned<'a> {
        // A handle bound by `new Worker(...)` is the one shape a parent's
        // listener can be traced through: the annotation is on `w.on(...)`
        // and the file it belongs to is on the `new`. A worker held in an
        // array or handed to a function annotates nothing, and its pair stays
        // the one nothing narrowed.
        let mut handles: HashMap<SymbolId, FileId> = HashMap::default();
        // The same for a channel, whose `new` is its own key.
        let mut channels: HashMap<SymbolId, NodeId> = HashMap::default();
        // And an end destructured out of one where it was made,
        // `const { port1, port2 } = new MessageChannel()`, by which end.
        let mut ends: HashMap<SymbolId, (NodeId, usize)> = HashMap::default();
        let mut found: Vec<(End, &'a TSType<'a>)> = Vec::new();
        let mut sent: Vec<(End, &'a Expression<'a>)> = Vec::new();
        // Each `new Worker` on a file written at it, with the `workerData` it
        // hands over where it writes one out.
        let mut handed: Vec<(FileId, Option<&'a Expression<'a>>)> = Vec::new();
        // What `parentPort` was bound to, `const port = parentPort`, which is
        // how a file that tests it for null once names it from then on.
        let mut parents: HashSet<SymbolId> = HashSet::default();
        for node in self.sem().nodes().iter() {
            match node.kind() {
                AstKind::NewExpression(ne) => {
                    if let Some(f) = self.graph.worker_entry(self.file, ne)
                        && self.names_worker(&ne.callee)
                    {
                        handed.push((f, worker_data_of(ne)));
                    }
                }
                AstKind::VariableDeclarator(d) => {
                    if let (BindingPattern::BindingIdentifier(id), Some(init)) = (&d.id, &d.init)
                        && self.end_of(init, &handles, &channels, &ends, &parents) == Some(End::Parent)
                        && let Some(s) = self.binding_sym(id)
                    {
                        parents.insert(s);
                        continue;
                    }
                    let Some(Expression::NewExpression(ne)) = &d.init else { continue };
                    if let BindingPattern::ObjectPattern(p) = &d.id
                        && is_channel(ne)
                    {
                        for prop in &p.properties {
                            let which = match crate::infer::prop_name(&prop.key).as_deref() {
                                Some("port1") => 0,
                                Some("port2") => 1,
                                _ => continue,
                            };
                            let id = match &prop.value {
                                BindingPattern::BindingIdentifier(id) => id,
                                BindingPattern::AssignmentPattern(a) => match &a.left {
                                    BindingPattern::BindingIdentifier(id) => id,
                                    _ => continue,
                                },
                                _ => continue,
                            };
                            if let Some(s) = self.binding_sym(id) {
                                ends.insert(s, (ne.node_id(), which));
                            }
                        }
                        continue;
                    }
                    let BindingPattern::BindingIdentifier(id) = &d.id else { continue };
                    if let Some(class) = self.class_value(&ne.callee)
                        && self.worklet_side(&class) == Some(false)
                    {
                        // The name written at the `new`, or the one a
                        // subclass's constructor hands `super`.
                        let written = match ne.arguments.get(1).and_then(|a| a.as_expression()) {
                            Some(Expression::StringLiteral(name)) => Some(name.value.to_string()),
                            _ => match self.a.worklet_class_names.get(&class).map(Vec::as_slice) {
                                Some([name]) => Some(name.clone()),
                                _ => None,
                            },
                        };
                        if let Some(name) = written
                            && let Some(s) = self.binding_sym(id)
                        {
                            self.a.worklet_node_bindings.insert(s, name);
                        }
                        continue;
                    }
                    if is_channel(ne) {
                        if let Some(s) = self.binding_sym(id) {
                            channels.insert(s, ne.node_id());
                        }
                        continue;
                    }
                    // The loader is what says this is a worker rather than a
                    // class of the program's own with the same name, and it
                    // already resolved the specifier: a `None` here is any
                    // other `new`.
                    let Some(f) = self.graph.worker_entry(self.file, ne) else { continue };
                    if let Some(s) = self.binding_sym(id) {
                        handles.insert(s, f);
                    }
                }
                AstKind::CallExpression(c) => {
                    let Expression::StaticMemberExpression(m) = &c.callee else { continue };
                    if m.property.name == "postMessage"
                        && let Some(arg) = c.arguments.first().and_then(|a| a.as_expression())
                        && let Some(end) = self.end_of(&m.object, &handles, &channels, &ends, &parents)
                    {
                        sent.push((end, arg));
                        continue;
                    }
                    let Some(ann) = message_listener(c) else { continue };
                    if let Some(end) = self.end_of(&m.object, &handles, &channels, &ends, &parents) {
                        found.push((end, ann));
                    }
                }
                // `port.onmessage = (e: MessageEvent<T>) => ...`, the
                // standard's handler attribute, which says the same as a
                // listener registered through a call.
                AstKind::AssignmentExpression(a) => {
                    let AssignmentTarget::StaticMemberExpression(m) = &a.left else { continue };
                    if m.property.name != "onmessage" {
                        continue;
                    }
                    let Some(ann) = first_param(&a.right).and_then(event_data) else { continue };
                    if let Some(end) = self.end_of(&m.object, &handles, &channels, &ends, &parents) {
                        found.push((end, ann));
                    }
                }
                _ => {}
            }
        }
        for (end, ann) in found {
            let ty = self.resolve(ann);
            // Refused here rather than at the `postMessage`, because the
            // annotation is what decided it and a program may write one and
            // never send anything. What a listener declares is what the other
            // end has to be able to hand over.
            if let Err(why) = crossable(&self.a, &ty) {
                self.err(ann.span(), format!("this cannot cross a port: {why}"));
            }
            // Recorded whichever way, so the listener the annotation is on
            // still checks against it: the build has stopped either way, and
            // two errors for one mistake is worse than one.
            //
            // The first annotation wins, which is what makes two listeners on
            // one port a redeclaration rather than a widening: they are handed
            // the same value and the second cannot make it two types.
            let side = self.slot(&end, true);
            if side.is_none() {
                *side = Some(ty);
            }
        }
        Scanned { sent, handed }
    }

    /// Whether a `new`'s callee is `node:worker_threads`' `Worker`: the name
    /// it was imported under, or a member of that name. The loader files a
    /// worker's file for exactly these two, so a `new` it resolved one for
    /// that is neither is a class of the program's own.
    fn names_worker(&self, callee: &Expression<'a>) -> bool {
        match callee {
            Expression::Identifier(id) => self.sym_of(id).is_some_and(|s| {
                self.a.ns_imports.get(&s).is_some_and(|n| n == "Worker")
                    || self.a.imports.get(&s).is_some_and(|(m, n)| m == "worker_threads" && n == "Worker")
            }),
            Expression::StaticMemberExpression(m) => m.property.name == "Worker",
            _ => false,
        }
    }

    /// Which end a listener's receiver names, where it names one.
    fn end_of(
        &self,
        obj: &Expression<'a>,
        handles: &HashMap<SymbolId, FileId>,
        channels: &HashMap<SymbolId, NodeId>,
        ends: &HashMap<SymbolId, (NodeId, usize)>,
        parents: &HashSet<SymbolId>,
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
                if let Some(&(at, which)) = ends.get(&sym) {
                    return Some(End::Channel(at, which));
                }
                if parents.contains(&sym) {
                    return Some(End::Parent);
                }
                // The worklet's global scope's `port`, which hears what
                // `audioWorklet.port` sends.
                if self.a.worklet_scope.1 == Some(sym) {
                    return Some(End::Worklet(String::new(), true));
                }
                match self.a.imports.get(&sym) {
                    Some((m, n)) if m == "worker_threads" && n == "parentPort" => {
                        Some(End::Parent)
                    }
                    _ => None,
                }
            }
            // `ch.port1` and `ch.port2`, where the program wrote
            // `new MessageChannel()`. A channel held in an array or handed to
            // a function annotates nothing, exactly as a worker does, and its
            // pair stays the one nothing narrowed.
            Expression::StaticMemberExpression(m)
                if matches!(m.property.name.as_str(), "port1" | "port2") =>
            {
                let Expression::Identifier(id) = &m.object else { return None };
                let at = *channels.get(&self.sym_of(id)?)?;
                Some(End::Channel(at, usize::from(m.property.name == "port2")))
            }
            // A worklet node's port and a processor's, each end naming the
            // processor it talks to. A class talking to more than one says
            // nothing about any of them here, and the read of its `port` is
            // where that is refused.
            Expression::StaticMemberExpression(m) if m.property.name == "port" => {
                match m.object.without_parentheses() {
                    // `context.audioWorklet.port`, the main thread's end of
                    // the conversation with the global scope, which every
                    // context's worklet has one of under the one name.
                    Expression::StaticMemberExpression(w) if w.property.name == "audioWorklet" => {
                        Some(End::Worklet(String::new(), false))
                    }
                    Expression::Identifier(id) => {
                        let name = self.a.worklet_node_bindings.get(&self.sym_of(id)?)?;
                        Some(End::Worklet(name.clone(), false))
                    }
                    Expression::ThisExpression(this) => {
                        let class = self.enclosing_class(this.node_id())?;
                        let processor = self.worklet_side(&class)?;
                        match self.a.worklet_class_names.get(&class)?.as_slice() {
                            [name] => Some(End::Worklet(name.clone(), processor)),
                            _ => None,
                        }
                    }
                    _ => None,
                }
            }
            // `wt.parentPort`, where the module was imported whole, and
            // `builtin.workers.parentPort`, where it is held as a value.
            Expression::StaticMemberExpression(m) if m.property.name == "parentPort" => {
                match self.module_of(&m.object) {
                    Some(Dep::Builtin("worker_threads")) => Some(End::Parent),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

impl<'a> Infer<'a> {
    /// The class a `this` is an instance of: the nearest class around it,
    /// through arrows, which keep `this`, and stopping at any other function,
    /// which binds its own.
    fn enclosing_class(&self, node: NodeId) -> Option<String> {
        let unit = self.graph.unit(self.file);
        let local = unit.local_node_id(node)?;
        let nodes = self.sem().nodes();
        let mut function_seen = false;
        for kind in nodes.ancestor_kinds(local) {
            match kind {
                AstKind::Function(_) if function_seen => return None,
                AstKind::Function(_) => function_seen = true,
                AstKind::MethodDefinition(_) | AstKind::PropertyDefinition(_) => function_seen = false,
                AstKind::Class(class) => {
                    let id = class.id.as_ref()?;
                    return self.a.class_scope.get(self.file as usize)?.get(id.name.as_str()).cloned();
                }
                _ => {}
            }
        }
        None
    }

    /// The worklet scope's own `port` read by name, typed by what the two
    /// ends of the conversation with `audioWorklet.port` annotated.
    pub(super) fn scope_port(&mut self, id: &IdentifierReference<'a>, sym: SymbolId) -> Option<Ty> {
        if self.a.worklet_scope.1 != Some(sym) {
            return None;
        }
        let ty = self.a.worklet_port_ty("", true);
        self.a.worklet_port_types.insert(id.node_id(), ty.clone());
        Some(ty)
    }

    /// What a `.port` read on a worklet node or a processor answers: the pair
    /// its processor's name carries, from the class the receiver is or the
    /// `const` a `new AudioWorkletNode(context, "name")` made. `None` for a
    /// receiver that is neither, and for one no name reaches while every pair
    /// is still `number` each way, which is what the library declares.
    pub(super) fn worklet_port(&mut self, m: &'a StaticMemberExpression<'a>, obj: &Ty) -> Option<Ty> {
        let Ty::Class(class) = obj.inner() else { return None };
        if self.a.worklet_scope.0.as_deref().is_some_and(|w| Infer::derives_from(&self.a, class, w)) {
            let ty = self.a.worklet_port_ty("", false);
            self.a.worklet_port_types.insert(m.node_id(), ty.clone());
            return Some(ty);
        }
        let processor = self.worklet_side(class)?;
        let mut names = self.a.worklet_class_names.get(class).cloned().unwrap_or_default();
        if let Expression::Identifier(id) = m.object.without_parentheses()
            && let Some(s) = self.sym_of(id)
            && let Some(name) = self.a.worklet_node_bindings.get(&s)
        {
            names.push(name.clone());
        }
        names.sort();
        names.dedup();
        let types: Vec<Ty> = names.iter().map(|n| self.a.worklet_port_ty(n, processor)).collect();
        let ty = match types.split_first() {
            Some((first, rest)) if rest.iter().all(|t| t == first) => first.clone(),
            Some(_) => {
                self.err(
                    m.span,
                    format!(
                        "this port talks to the processors {}, whose messages are different types, \
                         and a message is copied as the type its port carries",
                        names.join(", ")
                    ),
                );
                Ty::Error
            }
            // The global scope's conversation is keyed by the empty name and
            // is no processor's, so narrowing it says nothing about a node.
            None if self.a.worklet_ports.iter().all(|(k, (a, b))| k.is_empty() || (a.is_none() && b.is_none())) => {
                return None;
            }
            None => {
                self.err(
                    m.span,
                    "which processor this port talks to is not known here, so neither is what its \
                     messages are: read `port` off the `const` a `new AudioWorkletNode(context, \
                     \"name\")` made, or off `this` in a class `registerProcessor` names",
                );
                Ty::Error
            }
        };
        self.a.worklet_port_types.insert(m.node_id(), ty.clone());
        Some(ty)
    }
}

/// The processor name a node subclass's constructor hands `super`, where it
/// is written there as a string.
fn super_name(class: &Class<'_>) -> Option<String> {
    let ctor = class.body.body.iter().find_map(|e| match e {
        ClassElement::MethodDefinition(m) if m.kind == MethodDefinitionKind::Constructor => Some(m),
        _ => None,
    })?;
    let body = ctor.value.body.as_ref()?;
    body.statements.iter().find_map(|st| {
        let Statement::ExpressionStatement(es) = st else { return None };
        let Expression::CallExpression(c) = es.expression.without_parentheses() else { return None };
        if !matches!(c.callee, Expression::Super(_)) {
            return None;
        }
        match c.arguments.get(1).and_then(|a| a.as_expression()) {
            Some(Expression::StringLiteral(s)) => Some(s.value.to_string()),
            _ => None,
        }
    })
}

/// Whether a value of this type may cross a port, and what stops it where it
/// may not.
///
/// Three ways over, and which one a type takes is not a preference. A `number`
/// is a word. A `string` is *shared* rather than copied: it is immutable, so
/// the second one node's structured clone would have made is one no program
/// can tell from this. Everything else is **copied**, which is node's own
/// semantics rather than a concession: `postMessage` structured-clones, so a
/// sender that keeps its value has to see an unchanged one.
///
/// The copy is a function the emitter writes per layout, so what is left to
/// decide here is which layouts it can write one for. A field it could not
/// copy is refused by the *name of the field*, because that is where a program
/// can fix it.
pub fn crossable(a: &Analysis, t: &Ty) -> Result<(), String> {
    whole(a, t, true)
}

/// The same question for `structuredClone`.
///
/// Its copy stays on its thread and is never read back out of a cell, so a
/// union with no layout in common is copied as the member it is, whatever its
/// members are.
pub fn copyable(a: &Analysis, t: &Ty) -> Result<(), String> {
    whole(a, t, false)
}

fn whole(a: &Analysis, t: &Ty, sent: bool) -> Result<(), String> {
    // What may be a whole message is narrower than what may be a field of one,
    // and only at the top: a message travels as a `double` or as a pointer,
    // and a `boolean` is neither. Inside a record it costs nothing, the copy
    // being one `memcpy` over every field that is not counted.
    match t {
        Ty::Num | Ty::NumSet(_) => Ok(()),
        // `number | null` is a double too: it is one of the two shapes an
        // optional takes that costs no allocation, the absent one being a
        // payload no arithmetic produces rather than a box.
        Ty::Opt(inner, _) if inner.is_num() => Ok(()),
        _ if is_str(t) => Ok(()),
        // `string | null` goes over as the pointer it is: `undefined` is the
        // null pointer and `null` is a singleton, and sharing either is the
        // no-op a persistent count already makes it.
        Ty::Opt(inner, _) if is_str(inner) => Ok(()),
        // A `boolean` is neither a double nor a pointer, so it travels as
        // neither: it has an emit shape of its own, which is the whole of what
        // it needed.
        Ty::Bool | Ty::BoolLit(_) => Ok(()),
        _ if crossable_pointer(t) => carriable(a, t, &mut HashSet::default()),
        Ty::Opt(inner, _) if crossable_pointer(inner) => carriable(a, inner, &mut HashSet::default()),
        // A union whose members share no layout crosses as the `unknown` it
        // widens into, which is the cell the far end is handed whatever was
        // sent: each member has to be something that cell may hold.
        Ty::Sum(_) if sent => whole_sum(a, t),
        Ty::Opt(inner, _) if sent && matches!(**inner, Ty::Sum(_)) => whole_sum(a, inner),
        Ty::Sum(_) => carriable(a, t, &mut HashSet::default()),
        Ty::Opt(inner, _) if matches!(**inner, Ty::Sum(_)) => carriable(a, inner, &mut HashSet::default()),
        // What is left is one of two things and the walk tells them apart. A
        // type it cannot copy at all is refused for that, which is the more
        // useful reason and so is asked first. One it *can* copy is a value
        // that has no way of travelling on its own: a `boolean` is neither a
        // double nor a pointer, and inside a record it costs nothing.
        other => {
            carriable(a, other, &mut HashSet::default())?;
            Err(format!(
                "a `{}` is a value a message may hold rather than one a message may be: send a \
                 record carrying it",
                a.show(other)
            ))
        }
    }
}

fn is_str(t: &Ty) -> bool {
    matches!(t, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
}

/// A union with no layout in common as a whole message. It crosses as the
/// `unknown` cell the far end is handed, and is read back out of it by asking
/// the cell which member it holds, so each member has to be one the cell can
/// say it is: a primitive under a tag of its own, or a layout in a described
/// box. An array is neither, every array being one tag there whatever it
/// holds, and a record or a tuple the same.
fn whole_sum(a: &Analysis, t: &Ty) -> Result<(), String> {
    let members = a.tagged_members(t).unwrap_or_default();
    if let Some(m) = members.iter().find(|m| matches!(m.inner(), Ty::Array(_) | Ty::Dict(_) | Ty::Tuple(_))) {
        return Err(format!(
            "a `{}` is told apart at the far end by what the message is, and a `{}` in it arrives as \
             any array or record does: send a record carrying the value",
            a.show(t),
            a.show(m)
        ));
    }
    carriable(a, t, &mut HashSet::default())
}

/// Whether a whole message of this type travels as a pointer to a copy.
///
/// Everything a `postMessage` may be that is not a number and not a string,
/// which is the same list `carriable` walks and is written here as well because
/// only some of what may be a *field* may be a message: a `boolean` is neither
/// a double nor a pointer.
pub fn crossable_pointer(t: &Ty) -> bool {
    let t = t.inner();
    matches!(
        t,
        Ty::Array(_)
            | Ty::Tuple(_)
            | Ty::Shape(_)
            | Ty::Iface(_)
            | Ty::TypedArray(_)
            | Ty::DataView
            | Ty::ArrayBuffer
            | Ty::SharedArrayBuffer
            | Ty::Map(..)
            | Ty::Dict(_)
            | Ty::Set(_)
            | Ty::Date
            | Ty::RegExp
            | Ty::BigInt
            | Ty::Blob
            | Ty::File
            | Ty::CryptoKey
            | Ty::Class(_)
            // Whichever member the value is, by its own layout.
            | Ty::Union(_)
            // Its copy is read off the value: see `runtime/clone.c`.
            | Ty::Unknown
    )
}

/// Whether the emitted walk can copy a value of this type.
///
/// `seen` is every layout this walk has entered, so a type that reaches itself
/// is answered rather than walked for ever. The copy of one terminates for the
/// same reason at run time: the memo holds the half-built copy, which is what
/// makes this a structured clone and not a deep one.
///
/// A layout stays in `seen` once its walk is over. The walk stops at the first
/// refusal, so one met again has been proved or is still being walked, and
/// either answers yes until that walk says otherwise. Taking it off again made
/// every layout reachable by two paths walked once per path: tsc-ts's syntax
/// tree, posted between threads, did not finish in twenty minutes.
fn carriable(a: &Analysis, t: &Ty, seen: &mut HashSet<String>) -> Result<(), String> {
    // `undefined` is the null pointer and `null` is a singleton the module
    // emits, so an optional *pointer* is the pointer and two addresses the
    // walk already tests for. An optional boolean is a heap cell holding its
    // word, and its copy is a second cell: `runtime/clone.c`.
    if let Ty::Opt(inner, _) = t {
        return carriable(a, inner, seen);
    }
    match t {
        Ty::Num | Ty::NumSet(_) | Ty::Bool | Ty::BoolLit(_) | Ty::Null | Ty::Undef => Ok(()),
        _ if is_str(t) => Ok(()),
        // Copied as its value says, and a value no walk copies is
        // `DataCloneError` when it is met, which is node's answer too.
        Ty::Unknown => Ok(()),
        Ty::Array(e) => carriable(a, e, seen),
        // A typed array's payload is bytes and a buffer's is nothing else, so
        // the copy of either is one `memcpy` and there is nothing under it to
        // walk. A `SharedArrayBuffer` is not copied at all: the bytes are what
        // both threads are meant to read and its count is atomic for exactly
        // that.
        Ty::TypedArray(_) | Ty::ArrayBuffer | Ty::SharedArrayBuffer => Ok(()),
        // A `DataView` is the same object a typed array is, and its copy is
        // the same one: the buffer, and a view of the copy at the same offset.
        Ty::DataView => Ok(()),
        // Three values with nothing under them to walk. A `Date` is the
        // instant it holds, which is what the specification copies. A `bigint`
        // is its digits and immutable, so it is shared exactly as a string is.
        // A `RegExp` is its source and its flags; where the pattern was
        // written down its matcher is the emitter's and outlives every object
        // over it, and where it arrived as a string the copy parses it again.
        Ty::Date | Ty::BigInt | Ty::RegExp => Ok(()),
        // A `Blob`'s bytes are copied. It is immutable, so sharing one would
        // be observationally the copy but for `===`, which for an object is
        // identity and which node answers false on.
        Ty::Blob | Ty::File => Ok(()),
        // A `CryptoKey` copies its material, which node does too and which a
        // non-extractable key takes as well: what `extractable` governs is
        // `exportKey`, and a clone hands the material to another thread rather
        // than to the program.
        Ty::CryptoKey => Ok(()),
        // A function has no copy, and node's clone throws `DataCloneError`
        // where it meets one rather than where the message's type names one:
        // a graph whose type reaches a host object holding a callback is
        // sent all the time with no callback in it, or published, when it
        // crosses as itself. So the copy refuses one where it is present.
        Ty::Fn(_) => Ok(()),
        Ty::Map(k, v) => {
            carriable(a, k, seen)?;
            carriable(a, v, seen)
        }
        Ty::Dict(v) => carriable(a, v, seen),
        Ty::Set(k) => carriable(a, k, seen),
        Ty::Tuple(items) => {
            if !a.tuple_shape.contains_key(items.as_slice()) {
                return Err(format!("a `{}` has no layout in this program", a.show(t)));
            }
            for it in items {
                carriable(a, it, seen)?;
            }
            Ok(())
        }
        // A view of data members crosses as the value behind it, copied by
        // that value's own walk under a new witness over the same table:
        // what it may hold is what its members say.
        Ty::Iface(i) => carriable(a, &Ty::Shape(*i), seen),
        Ty::Shape(i) => {
            let key = format!("S{i}");
            if seen.contains(&key) {
                return Ok(());
            }
            let Some(sh) = a.shapes.get(*i as usize) else {
                return Err(format!("a `{}` has no layout in this program", a.show(t)));
            };
            // A type whose members are all methods is a witness rather than a
            // layout: what a slot of one holds is the value and the table of
            // its methods, and neither end of a port can call the other's code.
            if sh.iface {
                return Err(format!(
                    "a `{}` is a set of methods rather than a layout, and code does not cross \
                     a thread",
                    a.show(t)
                ));
            }
            seen.insert(key);
            let fields = sh.fields.clone();
            fields.iter().try_for_each(|f| {
                carriable(a, &f.ty, seen).map_err(|why| {
                    format!("`{}`, whose `{}` is the problem: {why}", a.show(t), f.name)
                })
            })
        }
        // The one class a message may hold, and the one node's own clone
        // answers with a class at all: it keeps `message` and the `name` where
        // that is a name the language has a class for, and drops the rest.
        // Here `Error` is a layout of exactly those two strings, so the copy
        // is the object rather than an approximation of it. A program that
        // declared its own `Error` has whatever it put in one, and falls
        // through to the refusal below.
        Ty::Class(c) if c == "Error" && a.builtin_error => Ok(()),
        // A subclass is refused rather than narrowed. Node answers a plain
        // `Error` for one, so the value that arrives is not the type the
        // sender wrote, and `structuredClone` is declared `<T>(v: T) => T`:
        // answering something narrower here would be a type this compiler
        // gave and `tsc` did not.
        Ty::Class(c) if a.builtin_error && Infer::derives_from(a, c, "Error") => Err(format!(
            "node's structured clone of a subclass of `Error` answers a plain `Error`, so a \
             `{c}` does not arrive as one. Send it as an `Error`"
        )),
        // A class instance is copied into its class, which is the one place
        // this copy is not node's and is documented as one:
        // `examples/divergent/clone_class.ts`. Node drops the prototype, so a
        // copy arrives there as a plain object with no methods and
        // `instanceof` false; here the layout is known while compiling, so
        // copying into it costs a `memcpy` and answers what a program that
        // wrote the class expects.
        //
        // A hierarchy is refused, and for the reason `parMap`'s share refuses
        // one: the walk is written from the fields the *static* type declares,
        // so a value that is a subclass has fields it would not reach and a
        // vtable the copy would carry into the wrong layout.
        Ty::Class(c) => {
            let key = format!("C{c}");
            if seen.contains(&key) {
                return Ok(());
            }
            let Some(info) = a.classes.get(c) else {
                return Err(format!("a `{c}` has no layout in this program"));
            };
            seen.insert(key);
            // Every class a value declared as this one may be, because the
            // copy is whichever of their walks the value's vtable names. A
            // subclass with a field this cannot copy stops the base too, which
            // is right: the base is what the program would have sent.
            let kin: Vec<String> = if info.polymorphic {
                a.class_order
                    .iter()
                    .filter(|n| Infer::derives_from(a, n, c))
                    .cloned()
                    .collect()
            } else {
                vec![c.clone()]
            };
            kin.iter().try_for_each(|d| {
                let fields = a.classes.get(d).map(|i| i.fields.clone()).unwrap_or_default();
                fields.iter().try_for_each(|f| {
                    carriable(a, &f.ty, seen)
                        .map_err(|why| format!("`{d}`, whose `{}` is the problem: {why}", f.name))
                })
            })
        }
        // A union of layouts is copied as whichever member the value is, the
        // number in its header saying which, so what has to hold is that each
        // member can be: node's clone has no limit on which object it is
        // handed.
        Ty::Union(u) => {
            let key = format!("U{u}");
            if seen.contains(&key) {
                return Ok(());
            }
            seen.insert(key);
            a
                .union_arms(*u)
                .into_iter()
                .try_for_each(|(_, layout, _)| carriable(a, &a.member_ty(&layout), seen))
        }
        // And a union with no layout in common is the member its tag names,
        // copied by that member's own walk.
        Ty::Sum(u) => {
            let key = format!("T{u}");
            if seen.contains(&key) {
                return Ok(());
            }
            let Some(sum) = a.sums.get(*u as usize) else {
                return Err(format!("a `{}` has no members in this program", a.show(t)));
            };
            seen.insert(key);
            sum.members.iter().try_for_each(|m| carriable(a, m, seen))
        }
        other => Err(format!(
            "a `{}` is not a layout this compiler can copy: a message holds numbers, booleans, \
             strings, arrays, typed arrays, buffers, tables, tuples and records of those",
            a.show(other)
        )),
    }
}

/// The two module properties whose type is a property of the *file* asking
/// rather than of anything at the call.
///
/// `parentPort` is the port a worker's own file reaches back through, so what
/// crosses it is that file's pair swapped, and `workerData` is what the
/// `new Worker`s naming that file hand it. `api::property` answers from the
/// table and the table has no file, so both halves of the compiler ask this
/// first and fall through to the table for everything else. One function, so
/// the two cannot disagree about what crosses.
pub fn port_property(a: &Analysis, file: FileId, module: &str, member: &str) -> Option<Ty> {
    if module == "worker_threads" && member == "parentPort" {
        return Some(a.parent_port_ty(file).opt_with(Nullish::NULL));
    }
    // Null beside it because the file may be evaluated by the main thread
    // too, where `workerData` is null.
    if module == "worker_threads" && member == "workerData" {
        return a.worker_data.get(&file).map(|t| t.clone().opt_with(Nullish::NULL));
    }
    None
}

/// The `workerData` a `new Worker(file, { workerData })` writes out, where
/// its options are a literal that names one.
fn worker_data_of<'a>(ne: &'a NewExpression<'a>) -> Option<&'a Expression<'a>> {
    let Expression::ObjectExpression(o) = ne.arguments.get(1)?.as_expression()?.without_parentheses() else {
        return None;
    };
    o.properties.iter().find_map(|p| match p {
        ObjectPropertyKind::ObjectProperty(p) if p.key.static_name().as_deref() == Some("workerData") => Some(&p.value),
        _ => None,
    })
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
    let dom = match m.property.name.as_str() {
        "on" | "once" | "addListener" => false,
        "addEventListener" => true,
        _ => return None,
    };
    let Some(Expression::StringLiteral(name)) = c.arguments.first().and_then(|a| a.as_expression())
    else {
        return None;
    };
    if name.value != "message" {
        return None;
    }
    let ann = first_param(c.arguments.get(1).and_then(|a| a.as_expression())?)?;
    if dom { event_data(ann) } else { Some(ann) }
}

/// The annotation on a function's first parameter, where it has one.
fn first_param<'a>(cb: &'a Expression<'a>) -> Option<&'a TSType<'a>> {
    let first = match cb.without_parentheses() {
        Expression::ArrowFunctionExpression(f) => f.params.items.first(),
        Expression::FunctionExpression(f) => f.params.items.first(),
        _ => None,
    }?;
    Some(&first.type_annotation.as_ref()?.type_annotation)
}

/// `T` out of `MessageEvent<T>`, which is what a standard listener's
/// parameter says crossed. A bare `MessageEvent` says nothing, and the pair
/// stays whatever else narrowed it.
fn event_data<'a>(ann: &'a TSType<'a>) -> Option<&'a TSType<'a>> {
    let TSType::TSTypeReference(r) = ann else { return None };
    let TSTypeName::IdentifierReference(id) = &r.type_name else { return None };
    if id.name != "MessageEvent" {
        return None;
    }
    r.type_arguments.as_ref()?.params.first()
}
