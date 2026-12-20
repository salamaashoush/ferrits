//! Structural interface entries use the same MIR adapters as function values.

use std::sync::Arc;
use super::*;
use super::lambda::AdapterInput;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum PropertyAccess {
    Read,
    Write,
    Index,
    Has(bool),
    /// The value written as JSON into the writer `ts_json_active` answers.
    Json,
    /// The value printed at this depth into the inspector's buffer.
    Inspect,
    /// The value's own property names, as `Object.keys` answers them.
    Keys,
    /// Whether the value holds the member as something to call, which an
    /// optional method of a structural type asks before calling it: a table
    /// is per layout, and whether a layout's optional field holds a function
    /// is per value.
    Present,
    /// The value as this layout of data members, for code compiled against
    /// the layout and handed the view.
    Layout(u32),
    /// The member removed from the value: whether a layout keeps it in a
    /// field with a presence bit, among the properties past its type, or
    /// not at all is the table's to know.
    Delete,
    /// Dynamic computed property write `v[k] = val` through a view.
    IndexWrite,
    /// Dynamic computed property deletion `delete v[k]` through a view.
    IndexDelete,
}

/// What `this` is when a method read as a value is called.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::build) enum MethodThis {
    /// Whatever the call names, which is JavaScript's rule.
    Detached,
    /// The object it was read off. Where an instance is read into a layout,
    /// the layout is a copy, and a call through the copy naming the copy
    /// as `this` would hand a method a receiver of another type: the
    /// object it came from is the receiver node's `o.m()` has.
    Object,
}

impl<'a> Builder<'a> {
    pub(in crate::build) fn ensure_witness_table(&mut self, symbol: &str, receiver: &Ty, shape: u32) {
        self.forgiving_witnesses.remove(symbol);
        self.ensure_witness_table_inner(symbol, receiver, shape);
    }

    pub(in crate::build) fn ensure_witness_table_forgiving(&mut self, symbol: &str, receiver: &Ty, shape: u32) {
        if self.witnesses.contains_key(symbol) {
            return;
        }
        self.forgiving_witnesses.insert(symbol.to_string());
        self.ensure_witness_table_inner(symbol, receiver, shape);
    }

    fn ensure_witness_table_inner(&mut self, symbol: &str, receiver: &Ty, shape: u32) {
        if self.witnesses.contains_key(symbol) { return; }
        // Register before adapting recursive signatures. Stable declared slots
        // remain null until a call, read, or write actually requests them.
        let unwrapped = crate::mir::is_unwrapped_iface_receiver(self.a, receiver);
        self.witnesses.insert(symbol.to_string(), WitnessTable {
            receiver: receiver.clone(), value: None,
            entries: vec![None; 3 * self.a.shapes[shape as usize].fields.len()],
            properties: Vec::new(), view: Some(shape), unwrapped,
        });
        self.view_tables.entry(shape).or_default().insert(symbol.to_string());
        if self.defer_witnesses {
            return;
        }
        if self.erased_views.contains(&shape) {
            self.ensure_witness_value(symbol);
        }
        let entries = self.view_entries.get(&shape).cloned().unwrap_or_default();
        for entry in entries { self.ensure_witness_entry(symbol, shape, entry); }
        let count = self.view_properties.get(&shape).map_or(0, Vec::len);
        for index in 0..count { self.ensure_view_property(symbol, shape, index); }
    }

    /// Runtime-refusal witness stub (`ts_unknown_cast`) matching `target`'s ABI,
    /// used only for incompatible slots of forgiving `view_flows`-propagated tables.
    fn shared_refusal_stub(&mut self, target: &crate::ty::FnTy) -> String {
        let key = Self::canonical_vt_fn(target, false);
        if let Some(name) = self.shared_vt_refusals.get(&key).cloned() {
            return name;
        }
        let name = format!("vt.refuse.{}", self.shared_vt_refusals.len());
        self.shared_vt_refusals.insert(key.clone(), name.clone());
        let saved = self.swap_out();
        let _ = self.start_adapter_body(&name, &key, Ty::Undef, None);
        self.body.small = true;
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        self.extra.push(body);
        name
    }

    fn refusal_stub_for_entry(&mut self, operation: usize, field: &crate::infer::Field) -> Option<String> {
        match operation {
            0 => {
                let Ty::Fn(target) = field.ty.inner() else { return None };
                Some(self.shared_refusal_stub(target))
            }
            1 => {
                let target_ty = Self::canonical_vt_ty(&field.ty);
                Some(self.shared_refusal_stub(&crate::ty::FnTy::new(Vec::new(), target_ty)))
            }
            2 => {
                let target_ty = Self::canonical_vt_ty(&field.ty);
                Some(self.shared_refusal_stub(&crate::ty::FnTy::new(vec![target_ty], Ty::Void)))
            }
            _ => None,
        }
    }

    fn shared_property_refusal_stub(&mut self, access: PropertyAccess) -> String {
        let (disc, extra) = match access {
            PropertyAccess::Read => (0u8, 0u32),
            PropertyAccess::Write => (1, 0),
            PropertyAccess::Index => (2, 0),
            PropertyAccess::Has(_) => (3, 0),
            PropertyAccess::Json | PropertyAccess::Inspect | PropertyAccess::Delete => (4, 0),
            PropertyAccess::Keys => (5, 0),
            PropertyAccess::Present => (6, 0),
            PropertyAccess::Layout(target) => (7, target),
            PropertyAccess::IndexWrite => (8, 0),
            PropertyAccess::IndexDelete => (9, 0),
        };
        if let Some(name) = self.shared_vt_prop_refusals.get(&(disc, extra)).cloned() {
            return name;
        }
        let name = format!("vt.prop.refuse.{}", self.shared_vt_prop_refusals.len());
        self.shared_vt_prop_refusals.insert((disc, extra), name.clone());
        let saved = self.swap_out();
        match access {
            PropertyAccess::Has(_) => {
                self.body = Body::new(name.clone(), (Ty::Num, Repr::Int));
                let receiver = self.body.new_local(Ty::Undef, Repr::F64, None);
                let key = self.body.new_local(Ty::Str, Repr::F64, None);
                let count = self.body.new_local(Ty::Num, Repr::Int, None);
                self.body.params.extend([receiver, key, count]);
                let entry = self.fresh();
                self.reachable.clear();
                self.start_entry(entry);
            }
            PropertyAccess::Index => {
                let target = crate::ty::FnTy::new(vec![Ty::Str], Ty::Unknown);
                let _ = self.start_adapter_body(&name, &target, Ty::Undef, None);
            }
            PropertyAccess::IndexWrite => {
                let target = crate::ty::FnTy::new(vec![Ty::Str, Ty::Unknown], Ty::Void);
                let _ = self.start_adapter_body(&name, &target, Ty::Undef, None);
            }
            PropertyAccess::IndexDelete => {
                let target = crate::ty::FnTy::new(vec![Ty::Str], Ty::Bool);
                let _ = self.start_adapter_body(&name, &target, Ty::Undef, None);
            }
            _ => {
                let (params, ret) = match access {
                    PropertyAccess::Keys => (Vec::new(), Ty::Array(Arc::new(Ty::Str))),
                    PropertyAccess::Present => (Vec::new(), Ty::Bool),
                    PropertyAccess::Layout(target) => (Vec::new(), self.a.shape_ty(target)),
                    PropertyAccess::Read => (Vec::new(), Ty::Unknown),
                    PropertyAccess::Write => (vec![Ty::Unknown], Ty::Void),
                    _ => (Vec::new(), Ty::Void),
                };
                let target = crate::ty::FnTy::new(params, ret);
                let _ = self.start_adapter_body(&name, &target, Ty::Undef, None);
            }
        }
        self.body.small = true;
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        self.extra.push(body);
        name
    }

    /// Requests only visit receivers of this view. Keep the index alongside
    /// table registration so erasure, declared entries, and dynamic properties
    /// share one lookup instead of scanning every table for each operation.
    pub(in crate::build) fn tables_of_view(&self, view: u32) -> Vec<String> {
        self.view_tables.get(&view).into_iter().flatten().cloned().collect()
    }

    /// Every bound call passes through this request, including calls emitted by
    /// adapters. Existing and future receivers therefore build the same slots,
    /// and nested views propagate demand without a separate reachability pass.
    pub(in crate::build) fn request_view_entry(&mut self, view: u32, entry: u32) {
        let declared = 3 * self.a.shapes[view as usize].fields.len();
        if entry as usize >= declared { return; } // Dynamic properties have their own requests.
        if !self.view_entries.entry(view).or_default().insert(entry) { return; }
        if self.defer_witnesses {
            return;
        }
        let tables = self.tables_of_view(view);
        for symbol in tables { self.ensure_witness_entry(&symbol, view, entry); }
    }

    fn canonical_vt_ty(ty: &Ty) -> Ty {
        match ty {
            Ty::Any => Ty::Unknown,
            _ => ty.clone(),
        }
    }

    fn canonical_vt_fn(target: &crate::ty::FnTy, preserve_this: bool) -> crate::ty::FnTy {
        let mut out = target.clone();
        out.properties = None;
        out.overloads = None;
        out.any = false;
        out.params = out.params.iter().map(Self::canonical_vt_ty).collect();
        out.ret = Self::canonical_vt_ty(&out.ret);
        if !preserve_this {
            out.this_param = None;
        }
        out
    }

    fn ensure_witness_entry(&mut self, symbol: &str, view: u32, entry: u32) {
        let forgiving = self.forgiving_witnesses.contains(symbol);
        let saved_announce = self.announce;
        let refusals_before = self.refusals.len();
        if forgiving {
            self.announce = false;
        }
        self.ensure_witness_entry_inner(symbol, view, entry, forgiving, refusals_before);
        if forgiving {
            self.announce = saved_announce;
        }
    }

    fn ensure_witness_entry_inner(
        &mut self,
        symbol: &str,
        view: u32,
        entry: u32,
        forgiving: bool,
        refusals_before: usize,
    ) {
        let count = self.a.shapes[view as usize].fields.len();
        let slot = entry as usize % count;
        let operation = entry as usize / count;
        let field = self.a.shapes[view as usize].fields[slot].clone();
        let receiver = self.witnesses[symbol].receiver.clone();
        // A class whose file the program only names for its types has no
        // instance and no bodies, so nothing ever reaches its entries: they
        // are the absent witness's rather than calls to methods never built.
        let unbuilt = matches!(receiver.inner(), Ty::Class(c) if self.a.unbuilt_classes.contains(c));
        if receiver == Ty::Undef || unbuilt {
            return self.ensure_absent_entry(symbol, view, entry, operation, slot, &field);
        }
        if let Ty::Module(Dep::Builtin(module)) = receiver {
            self.ensure_module_entry(symbol, (view, entry), operation, slot, module, &field);
            if forgiving && self.refusals.len() > refusals_before {
                self.refusals.truncate(refusals_before);
                self.refused = None;
                let stub = self.refusal_stub_for_entry(operation, &field);
                self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = stub;
            }
            return;
        }
        if let Ty::Module(Dep::File(file)) = receiver {
            self.ensure_file_module_entry(symbol, (view, entry), operation, slot, file, &field);
            if forgiving && self.refusals.len() > refusals_before {
                self.refusals.truncate(refusals_before);
                self.refused = None;
                let stub = self.refusal_stub_for_entry(operation, &field);
                self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = stub;
            }
            return;
        }
        if self.witnesses[symbol].entries[entry as usize].is_some() {
            return;
        }
        let held = self.a.data_member(&receiver, &field.name)
            .or_else(|| matches!(receiver.inner(), Ty::Fn(_) | Ty::Unknown).then_some(Ty::Unknown))
            .or_else(|| {
                (matches!(receiver.inner(), Ty::Iface(_))
                    && self.a.bound_method(&receiver, &field.name).is_none())
                .then_some(Ty::Unknown)
            })
            .or_else(|| {
                (operation == 0
                    && (matches!(receiver.inner(), Ty::Dict(_))
                        || matches!(
                            receiver.inner(),
                            Ty::Class(c) if self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                        )))
                .then_some(Ty::Unknown)
            })
            .or_else(|| {
                (matches!(receiver.inner(), Ty::Class(c) if c == "Error")
                    && !matches!(field.ty.inner(), Ty::Fn(_))
                    && self.a.bound_method(&receiver, &field.name).is_none())
                .then_some(Ty::Unknown)
            });
        let source = if operation == 0 || (operation == 1 && held.is_none()) {
            self.a.bound_method(&receiver, &field.name)
        } else { None };
        let may_rest = matches!(receiver.inner(), Ty::Shape(s) if self.may_hold_rest(*s))
            || matches!(
                receiver.inner(),
                Ty::Class(c)
                    if crate::infer::class_rest_slot(self.a, c).is_some()
                        || self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
            );
        // Fast dedup: any receiver that lacks this field (and has no overflow
        // rest record or Dict storage) returns `undefined` converted to `field.ty`,
        // independent of the receiver. For non-`double` returns, leave the slot
        // `None` so the emitter produces `null`/`false` directly without a stub;
        // keep a shared `vt.undef.get.*` stub for `double` to avoid any
        // `OPT_NUM_UNDEF` ambiguity when `place_ty` returns `None`.
        if operation == 1
            && held.is_none()
            && source.is_none()
            && !may_rest
            && !matches!(receiver.inner(), Ty::Dict(_))
        {
            if field.ty.ll_ret() != "double" {
                return;
            }
            let target_ty = Self::canonical_vt_ty(&field.ty);
            if let Some(shared) = self.shared_vt_undef_getters.get(&target_ty).cloned() {
                self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(shared);
                return;
            }
            let shared = format!("vt.undef.get.{}", self.shared_vt_undef_getters.len());
            self.shared_vt_undef_getters.insert(target_ty.clone(), shared.clone());
            self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(shared.clone());
            let saved = self.swap_out();
            let target = crate::ty::FnTy::new(Vec::new(), target_ty.clone());
            let _ = self.start_adapter_body(&shared, &target, Ty::Undef, None);
            self.body.small = true;
            let body = self.finish_adapter_body(
                RValue::Use(Operand::Const(Const::Undef)),
                Ty::Undef,
                Repr::F64,
                &target_ty,
            );
            self.swap_in(saved);
            if forgiving && self.refusals.len() > refusals_before {
                self.refusals.truncate(refusals_before);
                self.refused = None;
                self.shared_vt_undef_getters.remove(&target_ty);
                let stub = self.shared_refusal_stub(&target);
                self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(stub);
            } else {
                self.extra.push(body);
            }
            return;
        }
        match operation {
            0 => {
                let Ty::Fn(target) = field.ty.inner() else { return };
                let preserve_this = source.is_none();
                if preserve_this && !matches!(held.as_ref().map(Ty::inner), Some(Ty::Unknown | Ty::Any)) {
                    if forgiving && !field.optional {
                        let stub = self.shared_refusal_stub(target);
                        self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(stub);
                    }
                    return;
                }
                let canon_target = Self::canonical_vt_fn(target, preserve_this);
                let key = (receiver.clone(), field.name.clone(), canon_target.clone(), canon_target.min_args);
                if let Some(shared) = self.shared_vt_methods.get(&key).cloned() {
                    self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(shared);
                    return;
                }
                let shared = format!("vt.m.{}", self.shared_vt_methods.len());
                self.shared_vt_methods.insert(key.clone(), shared.clone());
                self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(shared.clone());
                let saved = self.swap_out();
                let built = self.witness_entry(&shared, &receiver, &field.name, held.as_ref(), source.as_ref(), &canon_target);
                self.swap_in(saved);
                if forgiving && (built.is_err() || self.refusals.len() > refusals_before) {
                    self.refusals.truncate(refusals_before);
                    self.refused = None;
                    self.shared_vt_methods.remove(&key);
                    let stub = self.shared_refusal_stub(&canon_target);
                    self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(stub);
                } else {
                    match built {
                        Ok(body) => self.extra.push(body),
                        Err(error) => self.record(error),
                    }
                }
            }
            1 => {
                let is_method_val = held.is_none() && source.is_some();
                let target_ty = Self::canonical_vt_ty(&field.ty);
                let key = (receiver.clone(), field.name.clone(), target_ty.clone(), is_method_val);
                if let Some(shared) = self.shared_vt_getters.get(&key).cloned() {
                    self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(shared);
                    return;
                }
                let shared = format!("vt.get.{}", self.shared_vt_getters.len());
                self.shared_vt_getters.insert(key.clone(), shared.clone());
                self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(shared.clone());
                let saved = self.swap_out();
                let built = if !is_method_val {
                    self.witness_getter(&shared, &receiver, &field.name, held.as_ref(), &target_ty)
                } else {
                    self.witness_unbound(&shared, &receiver, &field.name, &target_ty, MethodThis::Detached)
                };
                self.swap_in(saved);
                if forgiving && (built.is_err() || self.refusals.len() > refusals_before) {
                    self.refusals.truncate(refusals_before);
                    self.refused = None;
                    self.shared_vt_getters.remove(&key);
                    let stub = self.shared_refusal_stub(&crate::ty::FnTy::new(Vec::new(), target_ty));
                    self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(stub);
                } else {
                    match built {
                        Ok(body) => self.extra.push(body),
                        Err(error) => self.record(error),
                    }
                }
            }
            2 => {
                let unwritable = matches!(receiver.inner(), Ty::Class(c)
                    if self.a.classes.get(c).is_some_and(|ci| ci.field(&field.name).is_none() && !ci.setters.contains_key(&field.name))
                        && (self.a.proto_slot(c, &field.name).is_some()
                            || self.a.classes.get(c).is_some_and(|ci| ci.getters.contains_key(&field.name))));
                let kind = match (held.as_ref().filter(|_| !unwritable), self.rest_receiver(&receiver)) {
                    (Some(_), _) => 0u8,
                    (None, Some(_)) if !unwritable && !matches!(field.ty.inner(), Ty::Fn(_)) => 1u8,
                    (None, None)
                        if !unwritable
                            && !matches!(field.ty.inner(), Ty::Fn(_))
                            && matches!(receiver.inner(), Ty::Class(c) if crate::infer::class_rest_slot(self.a, c).is_some()) =>
                    {
                        2u8
                    }
                    (None, None) if matches!(receiver.inner(), Ty::Dict(_)) => 3u8,
                    _ => return,
                };
                let target_ty = Self::canonical_vt_ty(&field.ty);
                let key = (receiver.clone(), field.name.clone(), target_ty.clone(), kind);
                if let Some(shared) = self.shared_vt_setters.get(&key).cloned() {
                    self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(shared);
                    return;
                }
                let shared = format!("vt.set.{}", self.shared_vt_setters.len());
                self.shared_vt_setters.insert(key.clone(), shared.clone());
                self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(shared.clone());
                let saved = self.swap_out();
                let built = match kind {
                    0 => self.witness_setter(&shared, &receiver, &field.name, held.as_ref().expect("held"), &target_ty),
                    1 => {
                        let shape = self.rest_receiver(&receiver).expect("rest shape");
                        self.witness_rest_setter(&shared, &receiver, shape, &field.name, &target_ty)
                    }
                    2 => {
                        let Ty::Class(class) = receiver.inner().clone() else { unreachable!() };
                        self.witness_class_rest_setter(&shared, &receiver, &class, &field.name, &target_ty)
                    }
                    3 => self.witness_record_setter(&shared, &receiver, &field.name, &target_ty),
                    _ => unreachable!(),
                };
                self.swap_in(saved);
                if forgiving && (built.is_err() || self.refusals.len() > refusals_before) {
                    self.refusals.truncate(refusals_before);
                    self.refused = None;
                    self.shared_vt_setters.remove(&key);
                    let stub = self.shared_refusal_stub(&crate::ty::FnTy::new(vec![target_ty], Ty::Void));
                    self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(stub);
                } else {
                    match built {
                        Ok(body) => self.extra.push(body),
                        Err(error) => self.record(error),
                    }
                }
            }
            _ => {}
        }
    }

    /// One entry of the table one of node's modules stands behind an
    /// interface with. A namespace holds nothing, so the entry is the
    /// module's function of that name called with the method's own
    /// parameters, the options among them read off the types the interface
    /// gives them; read rather than called, it is that function as a value.
    /// A method the module has none of is one the interface made optional,
    /// and its slot stays empty.
    ///
    /// What the function answers is what the checker recorded as it took the
    /// module for the interface, `Analysis::module_methods`.
    fn ensure_module_entry(
        &mut self, symbol: &str, (view, entry): (u32, u32), operation: usize, slot: usize,
        module: &'static str, field: &crate::infer::Field,
    ) {
        if operation == 1
            && let Ty::Iface(sub_view) = *field.ty.inner()
            && let Some(sub_name) = crate::api::surface_name(&format!("{module}.{}", field.name))
        {
            let name = format!("{symbol}.get.{slot}");
            let table = self.witnesses.get_mut(symbol).expect("registered witness");
            if table.entries[entry as usize].is_some() {
                return;
            }
            table.entries[entry as usize] = Some(name.clone());
            let receiver = Ty::Module(Dep::Builtin(module));
            let saved = self.swap_out();
            let getter = crate::ty::FnTy::new(Vec::new(), field.ty.clone());
            self.start_adapter_body(&name, &getter, receiver, None);
            let (word, sub_ty, sub_repr) = self.module_word(Dep::Builtin(sub_name));
            let (rv, got, r) = self.witness(word, sub_ty, sub_repr, sub_view, &field.ty, Repr::F64);
            let body = self.finish_adapter_body(rv, got, r, &field.ty);
            self.swap_in(saved);
            self.extra.push(body);
            return;
        }
        let (Ty::Fn(target), Some(member)) = (field.ty.inner(), crate::api::find(module, &field.name)) else { return };
        let name = match operation {
            0 => format!("{symbol}.{slot}"),
            1 => format!("{symbol}.get.{slot}"),
            _ => return,
        };
        let table = self.witnesses.get_mut(symbol).expect("registered witness");
        if table.entries[entry as usize].is_some() { return; }
        table.entries[entry as usize] = Some(name.clone());
        let answer = self.a.module_methods.read().unwrap().get(&(module.to_string(), view, field.name.clone())).cloned();
        let Some(ret) = answer else {
            return self.refuse(format!(
                "`{module}.{}` behind `{}` was not checked as that method, so there is no call to write for it",
                field.name,
                self.a.show(&Ty::Iface(view)),
            ));
        };
        let receiver = Ty::Module(Dep::Builtin(module));
        let saved = self.swap_out();
        let built = if operation == 0 {
            self.api_method_body(&name, member, target, &ret, Some(receiver))
        } else {
            let getter = crate::ty::FnTy::new(Vec::new(), field.ty.clone());
            self.start_adapter_body(&name, &getter, receiver, None);
            self.api_method_value(member, target, &ret).map(|closure| {
                self.finish_adapter_body(closure, Ty::Fn(Arc::clone(target)), Repr::F64, &field.ty)
            })
        };
        self.swap_in(saved);
        match built {
            Ok(body) => self.extra.push(body),
            Err(error) => self.record(error),
        }
    }

    /// One entry of the table a file module namespace stands behind an
    /// interface with: exported functions, exported module-level variables
    /// (including function-valued `const` exports), and re-exported builtin
    /// module members.
    fn ensure_file_module_entry(
        &mut self, symbol: &str, (view, entry): (u32, u32), operation: usize, slot: usize,
        file: FileId, field: &crate::infer::Field,
    ) {
        if self.witnesses[symbol].entries[entry as usize].is_some() {
            return;
        }
        let member = self
            .a
            .file_module_members
            .get(&(file, view, field.name.clone()))
            .cloned()
            .or_else(|| {
                crate::infer::builtin_export(self.a, file, &field.name)
                    .map(|(m, mem)| crate::infer::FileModuleMember::Builtin(m, mem))
            })
            .or_else(|| {
                self.a
                    .exports
                    .get(file as usize)
                    .and_then(|ex| ex.get(&field.name))
                    .and_then(|e| {
                        if let Some(sym) = e.var {
                            Some(crate::infer::FileModuleMember::Var(sym))
                        } else {
                            e.func.clone().map(crate::infer::FileModuleMember::Func)
                        }
                    })
            });
        let Some(member) = member else {
            if operation == 1 && field.ty.ll_ret() == "double" {
                let target_ty = Self::canonical_vt_ty(&field.ty);
                if let Some(shared) = self.shared_vt_undef_getters.get(&target_ty).cloned() {
                    self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(shared);
                    return;
                }
                let shared = format!("vt.undef.get.{}", self.shared_vt_undef_getters.len());
                self.shared_vt_undef_getters.insert(target_ty.clone(), shared.clone());
                self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(shared.clone());
                let saved = self.swap_out();
                let target = crate::ty::FnTy::new(Vec::new(), target_ty.clone());
                let _ = self.start_adapter_body(&shared, &target, Ty::Undef, None);
                self.body.small = true;
                let body = self.finish_adapter_body(
                    RValue::Use(Operand::Const(Const::Undef)),
                    Ty::Undef,
                    Repr::F64,
                    &target_ty,
                );
                self.swap_in(saved);
                self.extra.push(body);
            }
            return;
        };
        let receiver = Ty::Module(Dep::File(file));
        match member {
            crate::infer::FileModuleMember::Builtin(module, mem) => {
                if operation == 1
                    && let Ty::Iface(sub_view) = *field.ty.inner()
                    && let Some(sub_name) = crate::api::surface_name(&format!("{module}.{mem}"))
                {
                    let name = format!("{symbol}.get.{slot}");
                    self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(name.clone());
                    let saved = self.swap_out();
                    let getter = crate::ty::FnTy::new(Vec::new(), field.ty.clone());
                    self.start_adapter_body(&name, &getter, receiver, None);
                    let (word, sub_ty, sub_repr) = self.module_word(Dep::Builtin(sub_name));
                    let (rv, got, r) = self.witness(word, sub_ty, sub_repr, sub_view, &field.ty, Repr::F64);
                    let body = self.finish_adapter_body(rv, got, r, &field.ty);
                    self.swap_in(saved);
                    self.extra.push(body);
                    return;
                }
                let (Ty::Fn(target), Some(api_member)) = (field.ty.inner(), crate::api::find(module, &mem)) else {
                    return;
                };
                let name = match operation {
                    0 => format!("{symbol}.{slot}"),
                    1 => format!("{symbol}.get.{slot}"),
                    _ => return,
                };
                self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(name.clone());
                let answer = {
                    let map = self.a.module_methods.read().unwrap();
                    map.get(&(module.to_string(), view, mem.clone()))
                        .or_else(|| map.get(&(module.to_string(), view, field.name.clone())))
                        .cloned()
                }
                .or_else(|| crate::api::typed::called_as(self.a, api_member, target).ok());
                let Some(ret) = answer else {
                    return self.refuse(format!(
                        "`{module}.{mem}` behind `{}` was not checked as that method, so there is no call to write for it",
                        self.a.show(&Ty::Iface(view)),
                    ));
                };
                let saved = self.swap_out();
                let built = if operation == 0 {
                    self.api_method_body(&name, api_member, target, &ret, Some(receiver))
                } else {
                    let getter = crate::ty::FnTy::new(Vec::new(), field.ty.clone());
                    self.start_adapter_body(&name, &getter, receiver, None);
                    self.api_method_value(api_member, target, &ret).map(|closure| {
                        self.finish_adapter_body(closure, Ty::Fn(Arc::clone(target)), Repr::F64, &field.ty)
                    })
                };
                self.swap_in(saved);
                match built {
                    Ok(body) => self.extra.push(body),
                    Err(error) => self.record(error),
                }
            }
            crate::infer::FileModuleMember::Func(key) => {
                let Some(sig) = self.a.fns.get(&key).cloned() else { return };
                match operation {
                    0 => {
                        let Ty::Fn(want_sig) = field.ty.inner() else { return };
                        let name = format!("{symbol}.{slot}");
                        self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(name.clone());
                        let saved = self.swap_out();
                        let (_, taken, count) = self.start_adapter_body(&name, want_sig, receiver, None);
                        let body = if let Some(nsig) = self.a.native_fns.get(&sig.ll_name).cloned() {
                            let mut call_args = Vec::with_capacity(nsig.params.len());
                            for (i, p) in nsig.params.iter().enumerate() {
                                let arg = taken
                                    .get(i)
                                    .map(|&l| Operand::Copy(Place::Local(l)))
                                    .unwrap_or(Operand::Const(Const::Undef));
                                let from_ty = want_sig.params.get(i).cloned().unwrap_or(p.ty.ts());
                                let (cv, ct, cr) = self.convert(RValue::Use(arg), from_ty, Repr::F64, &p.ty.ts(), p.ty.repr());
                                call_args.push(self.materialise(cv, ct, cr));
                            }
                            let ret_ty = nsig.ret.ts();
                            let ret_repr = nsig.ret.repr();
                            let rv = if nsig.unwinds() {
                                self.call_with(Callee::Native(nsig), call_args, ret_ty.clone(), ret_repr)
                            } else {
                                RValue::Call { func: Callee::Native(nsig), args: call_args }
                            };
                            self.finish_adapter_body(rv, ret_ty, ret_repr, &want_sig.ret)
                        } else {
                            let input = AdapterInput { sig: want_sig, taken: &taken, count };
                            let mut taken_sig = sig.as_value();
                            let mut args = Vec::new();
                            if let Some(this_ty) = taken_sig.this_param.take() {
                                let (trv, tt, tr) = self.convert(
                                    RValue::Use(Operand::Const(Const::Undef)),
                                    Ty::Undef,
                                    Repr::F64,
                                    &this_ty,
                                    Repr::F64,
                                );
                                args.push(self.materialise(trv, tt, tr));
                            }
                            args.extend(self.adapter_arguments(&input, &taken_sig, &sig.param_repr));
                            if sig.takes_argc() {
                                args.push(Operand::Copy(Place::Local(count)));
                            }
                            let (ret, repr) = if sig.is_async || sig.is_generator {
                                (sig.call_result(), Repr::F64)
                            } else {
                                (sig.ret.clone(), sig.ret_repr)
                            };
                            let rv = self.call_with(Callee::Static(sig.ll_name.clone()), args, ret.clone(), repr);
                            self.finish_adapter_body(rv, ret, repr, &want_sig.ret)
                        };
                        self.swap_in(saved);
                        self.extra.push(body);
                    }
                    1 => {
                        let name = format!("{symbol}.get.{slot}");
                        self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(name.clone());
                        let saved = self.swap_out();
                        let getter = crate::ty::FnTy::new(Vec::new(), field.ty.clone());
                        self.start_adapter_body(&name, &getter, receiver, None);
                        let (rv, got, repr) = self.fn_as_value(&key, &sig);
                        let body = self.finish_adapter_body(rv, got, repr, &field.ty);
                        self.swap_in(saved);
                        self.extra.push(body);
                    }
                    _ => {}
                }
            }
            crate::infer::FileModuleMember::Var(var_sym) => {
                let sym = self.a.aliased(var_sym);
                let Some((global_name, var_ty, var_repr)) = self
                    .globals
                    .get(&sym)
                    .or_else(|| self.globals.get(&var_sym))
                    .cloned()
                else {
                    return;
                };
                match operation {
                    0 => {
                        let Ty::Fn(want_sig) = field.ty.inner() else { return };
                        let name = format!("{symbol}.{slot}");
                        self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(name.clone());
                        let saved = self.swap_out();
                        let (_, taken, count) = self.start_adapter_body(&name, want_sig, receiver, None);
                        let input = AdapterInput { sig: want_sig, taken: &taken, count };
                        let loaded = RValue::Load(Place::Global(global_name));
                        let source = match var_ty.inner() {
                            Ty::Fn(held_sig) => (**held_sig).clone(),
                            _ => (**want_sig).clone(),
                        };
                        let callable = Ty::Fn(Arc::new(source.clone()));
                        let (value, ty, repr) = self.adapt_one(loaded, var_ty, &callable, var_repr);
                        let callee = self.materialise(value, ty, repr);
                        let mut args = self.adapter_arguments(&input, &source, &[]);
                        if let Some(ref this_ty) = source.this_param {
                            let (trv, tt, tr) = self.convert(
                                RValue::Use(Operand::Const(Const::Undef)),
                                Ty::Undef,
                                Repr::F64,
                                this_ty,
                                Repr::F64,
                            );
                            args.insert(0, self.materialise(trv, tt, tr));
                        }
                        let rv = self.closure_call_n(
                            Callee::Closure(callee),
                            args,
                            Operand::Copy(Place::Local(count)),
                            source.ret.clone(),
                            Repr::F64,
                        );
                        let body = self.finish_adapter_body(rv, source.ret.clone(), Repr::F64, &want_sig.ret);
                        self.swap_in(saved);
                        self.extra.push(body);
                    }
                    1 => {
                        let name = format!("{symbol}.get.{slot}");
                        self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(name.clone());
                        let saved = self.swap_out();
                        let getter = crate::ty::FnTy::new(Vec::new(), field.ty.clone());
                        self.start_adapter_body(&name, &getter, receiver, None);
                        let rv = RValue::Load(Place::Global(global_name));
                        let body = self.finish_adapter_body(rv, var_ty, var_repr, &field.ty);
                        self.swap_in(saved);
                        self.extra.push(body);
                    }
                    _ => {}
                }
            }
        }
    }

    /// One entry of the table a method's `this` is read through when it
    /// was called with no receiver: the member's own entry, so the call
    /// through it is the one any receiver takes, throwing what node throws
    /// for a property of `undefined`.
    fn ensure_absent_entry(&mut self, symbol: &str, _view: u32, entry: u32, operation: usize, _slot: usize, field: &crate::infer::Field) {
        let (key_ty, target, helper) = match (operation, field.ty.inner()) {
            (0, Ty::Fn(target)) => {
                let canon = Self::canonical_vt_fn(target, false);
                (Ty::Fn(Arc::new(canon.clone())), canon, "ts_null_read")
            }
            (0, _) => return,
            (1, _) => {
                let ty = Self::canonical_vt_ty(&field.ty);
                (ty.clone(), crate::ty::FnTy::new(Vec::new(), ty), "ts_null_read")
            }
            _ => {
                let ty = Self::canonical_vt_ty(&field.ty);
                (ty.clone(), crate::ty::FnTy::new(vec![ty], Ty::Void), "ts_null_write")
            }
        };
        if self.witnesses[symbol].entries[entry as usize].is_some() { return; }
        let key = (field.name.clone(), operation as u8, key_ty);
        if let Some(shared) = self.shared_vt_absent_entries.get(&key).cloned() {
            self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(shared);
            return;
        }
        let name = format!("vt.absent.{}", self.shared_vt_absent_entries.len());
        self.shared_vt_absent_entries.insert(key, name.clone());
        self.witnesses.get_mut(symbol).expect("registered witness").entries[entry as usize] = Some(name.clone());
        let saved = self.swap_out();
        self.start_adapter_body(&name, &target, Ty::Undef, None);
        self.body.small = true;
        let key = Operand::Const(Const::Str(self.intern(&field.name)));
        let throws = self.rt_call(helper, vec![Operand::Const(Const::Int(0)), key], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(throws));
        self.terminate(Term::Unreachable);
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        self.extra.push(body);
    }

    /// The same for an operation the program asks of the value whole. Each
    /// has the entry its slot is called at; `undefined` prints as itself,
    /// and every other one is a read or a write through it.
    fn absent_property(&mut self, name: &str, member: &str, access: PropertyAccess) {
        let saved = self.swap_out();
        let key = match access {
            // The entry `property_adapter` writes, which a key is handed to.
            PropertyAccess::Index | PropertyAccess::Has(_) => {
                let ret = if access == PropertyAccess::Index { (Ty::Unknown, Repr::F64) } else { (Ty::Num, Repr::Int) };
                self.body = Body::new(name.to_string(), ret);
                let receiver = self.body.new_local(Ty::Undef, Repr::F64, None);
                let key = self.body.new_local(Ty::Str, Repr::F64, None);
                let count = self.body.new_local(Ty::Num, Repr::Int, None);
                self.body.params.extend([receiver, key, count]);
                let entry = self.fresh();
                self.reachable.clear();
                self.start_entry(entry);
                Some(Operand::Copy(Place::Local(key)))
            }
            PropertyAccess::IndexWrite => {
                let target = crate::ty::FnTy::new(vec![Ty::Str, Ty::Unknown], Ty::Void);
                let (_, taken, _) = self.start_adapter_body(name, &target, Ty::Undef, None);
                Some(Operand::Copy(Place::Local(taken[0])))
            }
            PropertyAccess::IndexDelete => {
                let target = crate::ty::FnTy::new(vec![Ty::Str], Ty::Bool);
                let (_, taken, _) = self.start_adapter_body(name, &target, Ty::Undef, None);
                Some(Operand::Copy(Place::Local(taken[0])))
            }
            _ => {
                let (params, ret) = match access {
                    PropertyAccess::Keys => (Vec::new(), Ty::Array(Arc::new(Ty::Str))),
                    PropertyAccess::Present => (Vec::new(), Ty::Bool),
                    PropertyAccess::Layout(target) => (Vec::new(), self.a.shape_ty(target)),
                    PropertyAccess::Read => (Vec::new(), Ty::Unknown),
                    PropertyAccess::Write => (vec![Ty::Unknown], Ty::Void),
                    _ => (Vec::new(), Ty::Void),
                };
                self.start_adapter_body(name, &crate::ty::FnTy::new(params, ret), Ty::Undef, None);
                matches!(access, PropertyAccess::Read | PropertyAccess::Write | PropertyAccess::Present)
                    .then(|| Operand::Const(Const::Str(self.intern(member))))
            }
        };
        let built = if let PropertyAccess::Inspect = access {
            let absent = Operand::Const(Const::Undef);
            self.ins_one(absent, &Ty::Undef, Repr::F64).map(|()| self.terminate(Term::Return(None)))
        } else {
            let absent = Operand::Const(Const::Int(0));
            let throws = match (access, key) {
                (PropertyAccess::Write | PropertyAccess::IndexWrite | PropertyAccess::IndexDelete, Some(key)) => {
                    self.rt_call("ts_null_write", vec![absent, key], Ty::Void, Repr::Int)
                }
                (PropertyAccess::Has(_), Some(key)) => {
                    self.rt_call("ts_null_in", vec![absent, key], Ty::Void, Repr::Int)
                }
                (_, Some(key)) => self.rt_call("ts_null_read", vec![absent, key], Ty::Void, Repr::Int),
                (_, None) => self.rt_call("ts_null_assert", vec![absent], Ty::Void, Repr::Int),
            };
            self.emit(StmtKind::Eval(throws));
            self.terminate(Term::Unreachable);
            Ok(())
        };
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        match built {
            Ok(()) => self.extra.push(body),
            Err(error) => self.record(error),
        }
    }

    /// Extend the table only with property operations the program requests.
    /// Existing and future receivers share the same stable slots.
    pub(in crate::build) fn view_property_slot(&mut self, view: u32, name: &str, access: PropertyAccess) -> u32 {
        let index = {
            let properties = self.view_properties.entry(view).or_default();
            if let Some(index) = properties.iter().position(|(n, a)| n == name && *a == access) {
                return self.a.shapes[view as usize].witness_property_slot(index);
            }
            properties.push((name.to_string(), access));
            properties.len() - 1
        };
        if self.defer_witnesses {
            return self.a.shapes[view as usize].witness_property_slot(index);
        }
        let tables = self.tables_of_view(view);
        for symbol in tables { self.ensure_view_property(&symbol, view, index); }
        self.a.shapes[view as usize].witness_property_slot(index)
    }

    fn ensure_view_property(&mut self, symbol: &str, view: u32, index: usize) {
        let forgiving = self.forgiving_witnesses.contains(symbol);
        let saved_announce = self.announce;
        let refusals_before = self.refusals.len();
        if forgiving {
            self.announce = false;
        }
        self.ensure_view_property_inner(symbol, view, index, forgiving, refusals_before);
        if forgiving {
            self.announce = saved_announce;
        }
    }

    fn ensure_view_property_inner(
        &mut self,
        symbol: &str,
        view: u32,
        index: usize,
        forgiving: bool,
        refusals_before: usize,
    ) {
        let (member, access) = self.view_properties[&view][index].clone();
        let table = self.witnesses.get_mut(symbol).expect("registered witness");
        if table.properties.get(index).is_some_and(Option::is_some) { return; }
        table.properties.resize(table.properties.len().max(index + 1), None);
        let receiver = table.receiver.clone();
        if receiver == Ty::Undef {
            let (disc, extra, key_member) = match access {
                PropertyAccess::Read => (0u8, 0u32, member.clone()),
                PropertyAccess::Write => (1, 0, member.clone()),
                PropertyAccess::Index => (2, 0, String::new()),
                PropertyAccess::Has(_) => (3, 0, String::new()),
                PropertyAccess::Json => (4, 0, String::new()),
                PropertyAccess::Inspect => (5, 0, String::new()),
                PropertyAccess::Keys => (6, 0, String::new()),
                PropertyAccess::Present => (7, 0, member.clone()),
                PropertyAccess::Layout(target) => (9, target, String::new()),
                PropertyAccess::Delete => (10, 0, String::new()),
                PropertyAccess::IndexWrite => (11, 0, String::new()),
                PropertyAccess::IndexDelete => (12, 0, String::new()),
            };
            let key = (key_member, disc, extra);
            if let Some(shared) = self.shared_vt_absent_props.get(&key).cloned() {
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared);
                return;
            }
            let shared = format!("vt.absent.prop.{}", self.shared_vt_absent_props.len());
            self.shared_vt_absent_props.insert(key, shared.clone());
            self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared.clone());
            return self.absent_property(&shared, &member, access);
        }
        // What a view holds is written and printed as the value it is, with
        // every property it has, so the entry is that value's own walk.
        // The walk depends ONLY on `(receiver, access)`, not `view`, so share
        // ONE body across all views that wrap the same receiver!
        if matches!(access, PropertyAccess::Json | PropertyAccess::Inspect | PropertyAccess::Keys) {
            let tag = match access {
                PropertyAccess::Json => 0u8,
                PropertyAccess::Inspect => 1u8,
                PropertyAccess::Keys => 2u8,
                _ => unreachable!(),
            };
            let key = (receiver.clone(), tag);
            if let Some(shared) = self.shared_vt_walks.get(&key).cloned() {
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared);
                return;
            }
            let shared = format!("vt.walk.{tag}.{}", self.shared_vt_walks.len());
            self.shared_vt_walks.insert(key.clone(), shared.clone());
            self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared.clone());
            let saved = self.swap_out();
            let built = self.witness_walk(&shared, &receiver, access);
            self.swap_in(saved);
            if forgiving && (built.is_err() || self.refusals.len() > refusals_before) {
                self.refusals.truncate(refusals_before);
                self.refused = None;
                self.shared_vt_walks.remove(&key);
                let stub = self.shared_property_refusal_stub(access);
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(stub);
            } else {
                match built {
                    Ok(mut body) => {
                        body.small = true;
                        self.extra.push(body);
                    }
                    Err(error) => self.record(error),
                }
            }
            return;
        }
        if matches!(access, PropertyAccess::Index | PropertyAccess::Has(_)) {
            let getter = if let PropertyAccess::Has(inherited) = access { self.property_has_getter(&receiver, inherited) }
                else { self.property_getter(&receiver) };
            if forgiving && (getter.is_err() || self.refusals.len() > refusals_before) {
                self.refusals.truncate(refusals_before);
                self.refused = None;
                let stub = self.shared_property_refusal_stub(access);
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(stub);
            } else {
                match getter {
                    Ok(getter) => self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(getter),
                    Err(error) => self.record(error),
                }
            }
            return;
        }
        if access == PropertyAccess::Present {
            let may_rest = matches!(receiver.inner(), Ty::Shape(s) if self.may_hold_rest(*s))
                || matches!(
                    receiver.inner(),
                    Ty::Class(c)
                        if crate::infer::class_rest_slot(self.a, c).is_some()
                            || self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                );
            if self.a.data_member(&receiver, &member).is_none()
                && self.a.bound_method(&receiver, &member).is_none()
                && !may_rest
                && !matches!(receiver.inner(), Ty::Dict(_) | Ty::Fn(_) | Ty::Unknown | Ty::Any | Ty::Iface(_))
            {
                return;
            }
            let key = (receiver.clone(), member.clone());
            if let Some(shared) = self.shared_vt_present.get(&key).cloned() {
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared);
                return;
            }
            let shared = format!("vt.present.{}", self.shared_vt_present.len());
            self.shared_vt_present.insert(key.clone(), shared.clone());
            self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared.clone());
            let saved = self.swap_out();
            let built = self.witness_present(&shared, &receiver, &member);
            self.swap_in(saved);
            if forgiving && (built.is_err() || self.refusals.len() > refusals_before) {
                self.refusals.truncate(refusals_before);
                self.refused = None;
                self.shared_vt_present.remove(&key);
                let stub = self.shared_property_refusal_stub(access);
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(stub);
            } else {
                match built {
                    Ok(body) => self.extra.push(body),
                    Err(error) => self.record(error),
                }
            }
            return;
        }
        if let PropertyAccess::Layout(target) = access {
            if matches!(receiver.inner(), Ty::Shape(own) if self.a.same_shape_layout(*own, target)) {
                let shared = format!("vt.layout.id.{target}");
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared.clone());
                if self.shared_vt_stubs.insert(shared.clone()) {
                    let saved = self.swap_out();
                    let built = self.witness_layout(&shared, &Ty::Shape(target), view, target);
                    self.swap_in(saved);
                    if forgiving && (built.is_err() || self.refusals.len() > refusals_before) {
                        self.refusals.truncate(refusals_before);
                        self.refused = None;
                        self.shared_vt_stubs.remove(&shared);
                        let stub = self.shared_property_refusal_stub(access);
                        self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(stub);
                    } else {
                        match built {
                            Ok(mut body) => {
                                body.small = true;
                                self.extra.push(body);
                            }
                            Err(error) => self.record(error),
                        }
                    }
                }
                return;
            }
            let can_convert = match receiver.inner() {
                Ty::Iface(_) | Ty::Unknown | Ty::Any | Ty::Fn(_) => true,
                Ty::Shape(own) => self.reads_into(receiver.inner(), target) || self.may_hold_rest(*own),
                Ty::Class(_) => self.reads_into(receiver.inner(), target),
                Ty::Dict(_) => true,
                _ => false,
            };
            if !can_convert {
                let shared = format!("vt.layout.refuse.{target}");
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared.clone());
                if self.shared_vt_stubs.insert(shared.clone()) {
                    let want = self.a.shape_ty(target);
                    let saved = self.swap_out();
                    let signature = crate::ty::FnTy::new(Vec::new(), want);
                    let _ = self.start_adapter_body(&shared, &signature, Ty::Undef, None);
                    self.body.small = true;
                    let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(refuse));
                    self.terminate(Term::Unreachable);
                    let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
                    self.swap_in(saved);
                    self.extra.push(body);
                }
                return;
            }
            let key = (receiver.clone(), target);
            if let Some(shared) = self.shared_vt_layouts.get(&key).cloned() {
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared);
                return;
            }
            let shared = format!("vt.layout.{}", self.shared_vt_layouts.len());
            self.shared_vt_layouts.insert(key.clone(), shared.clone());
            self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared.clone());
            let saved = self.swap_out();
            let built = self.witness_layout(&shared, &receiver, view, target);
            self.swap_in(saved);
            if forgiving && (built.is_err() || self.refusals.len() > refusals_before) {
                self.refusals.truncate(refusals_before);
                self.refused = None;
                self.shared_vt_layouts.remove(&key);
                let stub = self.shared_property_refusal_stub(access);
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(stub);
            } else {
                match built {
                    Ok(body) => self.extra.push(body),
                    Err(error) => self.record(error),
                }
            }
            return;
        }
        if access == PropertyAccess::Delete {
            let may_rest = matches!(receiver.inner(), Ty::Shape(s) if self.may_hold_rest(*s))
                || matches!(
                    receiver.inner(),
                    Ty::Class(c)
                        if crate::infer::class_rest_slot(self.a, c).is_some()
                            || self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                );
            if self.a.data_member(&receiver, &member).is_none()
                && !may_rest
                && !matches!(receiver.inner(), Ty::Dict(_) | Ty::Fn(_) | Ty::Unknown | Ty::Any | Ty::Iface(_))
            {
                return;
            }
            let key = (receiver.clone(), member.clone());
            if let Some(shared) = self.shared_vt_delete.get(&key).cloned() {
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared);
                return;
            }
            let shared = format!("vt.del.{}", self.shared_vt_delete.len());
            self.shared_vt_delete.insert(key.clone(), shared.clone());
            self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared.clone());
            let saved = self.swap_out();
            let built = self.witness_delete(&shared, &receiver, &member);
            self.swap_in(saved);
            if forgiving && (built.is_err() || self.refusals.len() > refusals_before) {
                self.refusals.truncate(refusals_before);
                self.refused = None;
                self.shared_vt_delete.remove(&key);
                let stub = self.shared_property_refusal_stub(access);
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(stub);
            } else {
                match built {
                    Ok(body) => self.extra.push(body),
                    Err(error) => self.record(error),
                }
            }
            return;
        }
        if access == PropertyAccess::IndexWrite {
            if let Some(shared) = self.shared_vt_index_writes.get(&receiver).cloned() {
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared);
                return;
            }
            let shared = format!("vt.idxw.{}", self.shared_vt_index_writes.len());
            self.shared_vt_index_writes.insert(receiver.clone(), shared.clone());
            self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared.clone());
            let saved = self.swap_out();
            let built = self.witness_index_write(&shared, &receiver);
            self.swap_in(saved);
            if forgiving && (built.is_err() || self.refusals.len() > refusals_before) {
                self.refusals.truncate(refusals_before);
                self.refused = None;
                self.shared_vt_index_writes.remove(&receiver);
                let stub = self.shared_property_refusal_stub(access);
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(stub);
            } else {
                match built {
                    Ok(body) => self.extra.push(body),
                    Err(error) => self.record(error),
                }
            }
            return;
        }
        if access == PropertyAccess::IndexDelete {
            if let Some(shared) = self.shared_vt_index_deletes.get(&receiver).cloned() {
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared);
                return;
            }
            let shared = format!("vt.idxd.{}", self.shared_vt_index_deletes.len());
            self.shared_vt_index_deletes.insert(receiver.clone(), shared.clone());
            self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared.clone());
            let saved = self.swap_out();
            let built = self.witness_index_delete(&shared, &receiver);
            self.swap_in(saved);
            if forgiving && (built.is_err() || self.refusals.len() > refusals_before) {
                self.refusals.truncate(refusals_before);
                self.refused = None;
                self.shared_vt_index_deletes.remove(&receiver);
                let stub = self.shared_property_refusal_stub(access);
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(stub);
            } else {
                match built {
                    Ok(body) => self.extra.push(body),
                    Err(error) => self.record(error),
                }
            }
            return;
        }
        let held = self.a.data_member(&receiver, &member)
            .or_else(|| {
                matches!(receiver.inner(), Ty::Fn(_) | Ty::Iface(_) | Ty::Unknown | Ty::Any)
                    .then_some(Ty::Unknown)
            });
        // A method the value's class has and the view does not declare is
        // still a property of the value, the function its prototype holds.
        if held.is_none() && access == PropertyAccess::Read && self.a.bound_method(&receiver, &member).is_some() {
            if !matches!(receiver.inner(), Ty::Class(_)) {
                if self.graph.units.iter().any(|u| u.program.source_type.is_javascript()) {
                    let shared = "vt.prop.opaque".to_string();
                    self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared.clone());
                    if self.shared_vt_stubs.insert(shared.clone()) {
                        let saved = self.swap_out();
                        let target = crate::ty::FnTy::new(Vec::new(), Ty::Unknown);
                        let _ = self.start_adapter_body(&shared, &target, Ty::Undef, None);
                        let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                        self.emit(StmtKind::Eval(refuse));
                        self.terminate(Term::Unreachable);
                        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
                        self.swap_in(saved);
                        self.extra.push(body);
                    }
                    return;
                }
                if forgiving {
                    let stub = self.shared_property_refusal_stub(access);
                    self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(stub);
                    return;
                }
                self.refuse(format!("method `{member}` has no property-value adapter"));
                return;
            }
            let key = (receiver.clone(), member.clone());
            if let Some(shared) = self.shared_vt_prop_reads.get(&key).cloned() {
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared);
                return;
            }
            let shared = format!("vt.pread.{}", self.shared_vt_prop_reads.len());
            self.shared_vt_prop_reads.insert(key.clone(), shared.clone());
            self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared.clone());
            let saved = self.swap_out();
            let built = self.witness_unbound(&shared, &receiver, &member, &Ty::Unknown, MethodThis::Object);
            self.swap_in(saved);
            if forgiving && (built.is_err() || self.refusals.len() > refusals_before) {
                self.refusals.truncate(refusals_before);
                self.refused = None;
                self.shared_vt_prop_reads.remove(&key);
                let stub = self.shared_property_refusal_stub(access);
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(stub);
            } else {
                match built {
                    Ok(body) => self.extra.push(body),
                    Err(error) => self.record(error),
                }
            }
            return;
        }
        if held.is_none()
            && access == PropertyAccess::Read
            && !matches!(receiver.inner(), Ty::Shape(s) if self.may_hold_rest(*s))
            && !matches!(
                receiver.inner(),
                Ty::Class(c)
                    if crate::infer::class_rest_slot(self.a, c).is_some()
                        || self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
            )
            && !matches!(receiver.inner(), Ty::Dict(_))
        {
            return;
        }
        if held.is_none()
            && access == PropertyAccess::Write
            && self.rest_receiver(&receiver).is_none()
            && !matches!(receiver.inner(), Ty::Class(c) if crate::infer::class_rest_slot(self.a, c).is_some())
            && !matches!(receiver.inner(), Ty::Dict(_))
        {
            return;
        }
        match access {
            PropertyAccess::Index | PropertyAccess::Has(_) => unreachable!("indexed queries use shared property adapters"),
            PropertyAccess::Json | PropertyAccess::Inspect | PropertyAccess::Keys => unreachable!("walks are built above"),
            PropertyAccess::Present => unreachable!("presence is built above"),
            PropertyAccess::Layout(_) => unreachable!("a layout's entry is built above"),
            PropertyAccess::Delete => unreachable!("a removal is built above"),
            PropertyAccess::IndexWrite | PropertyAccess::IndexDelete => {
                unreachable!("indexed mutations are built above")
            }
            PropertyAccess::Read => {
                let key = (receiver.clone(), member.clone());
                if let Some(shared) = self.shared_vt_prop_reads.get(&key).cloned() {
                    self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared);
                    return;
                }
                let shared = format!("vt.pread.{}", self.shared_vt_prop_reads.len());
                self.shared_vt_prop_reads.insert(key.clone(), shared.clone());
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared.clone());
                let saved = self.swap_out();
                let built = self.witness_getter(&shared, &receiver, &member, held.as_ref(), &Ty::Unknown);
                self.swap_in(saved);
                if forgiving && (built.is_err() || self.refusals.len() > refusals_before) {
                    self.refusals.truncate(refusals_before);
                    self.refused = None;
                    self.shared_vt_prop_reads.remove(&key);
                    let stub = self.shared_property_refusal_stub(access);
                    self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(stub);
                } else {
                    match built {
                        Ok(body) => self.extra.push(body),
                        Err(error) => self.record(error),
                    }
                }
            }
            PropertyAccess::Write => {
                let kind = match (held.as_ref(), self.rest_receiver(&receiver)) {
                    (Some(_), _) => 0u8,
                    (None, Some(_)) => 1u8,
                    (None, None)
                        if matches!(receiver.inner(), Ty::Class(c) if crate::infer::class_rest_slot(self.a, c).is_some()) =>
                    {
                        2u8
                    }
                    (None, None) if matches!(receiver.inner(), Ty::Dict(_)) => 3u8,
                    (None, None) => return,
                };
                let key = (receiver.clone(), member.clone(), Ty::Unknown, kind);
                if let Some(shared) = self.shared_vt_setters.get(&key).cloned() {
                    self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared);
                    return;
                }
                let shared = format!("vt.set.{}", self.shared_vt_setters.len());
                self.shared_vt_setters.insert(key.clone(), shared.clone());
                self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(shared.clone());
                let saved = self.swap_out();
                let built = match kind {
                    0 => self.witness_setter(&shared, &receiver, &member, held.as_ref().expect("held"), &Ty::Unknown),
                    1 => {
                        let shape = self.rest_receiver(&receiver).expect("rest shape");
                        self.witness_rest_setter(&shared, &receiver, shape, &member, &Ty::Unknown)
                    }
                    2 => {
                        let Ty::Class(c) = receiver.inner().clone() else { unreachable!() };
                        self.witness_class_rest_setter(&shared, &receiver, &c, &member, &Ty::Unknown)
                    }
                    3 => self.witness_record_setter(&shared, &receiver, &member, &Ty::Unknown),
                    _ => unreachable!(),
                };
                self.swap_in(saved);
                if forgiving && (built.is_err() || self.refusals.len() > refusals_before) {
                    self.refusals.truncate(refusals_before);
                    self.refused = None;
                    self.shared_vt_setters.remove(&key);
                    let stub = self.shared_property_refusal_stub(access);
                    self.witnesses.get_mut(symbol).expect("registered witness").properties[index] = Some(stub);
                } else {
                    match built {
                        Ok(body) => self.extra.push(body),
                        Err(error) => self.record(error),
                    }
                }
            }
        }
    }

    /// Whether the value a witness carries holds `name` as a member to call.
    pub(in crate::build) fn view_member_present(&mut self, recv: Operand, view: u32, name: &str) -> Operand {
        let slot = self.view_property_slot(view, name, PropertyAccess::Present);
        self.require_property_receiver(recv.clone());
        let rv = self.closure_call(Callee::Bound { witness: recv, view, slot }, Vec::new(), 0, Ty::Bool, Repr::Int);
        self.into_temp(rv, Ty::Bool, Repr::Int)
    }

    pub(in crate::build) fn view_property_get(&mut self, recv: Operand, view: u32, name: &str) -> (RValue, Ty, Repr) {
        let slot = self.view_property_slot(view, name, PropertyAccess::Read);
        self.require_property_receiver(recv.clone());
        let rv = self.closure_call(Callee::Bound { witness: recv, view, slot }, Vec::new(), 0, Ty::Unknown, Repr::F64);
        (rv, Ty::Unknown, Repr::F64)
    }

    pub(in crate::build) fn view_index_get(&mut self, recv: Operand, view: u32, key: Operand) -> RValue {
        let slot = self.view_property_slot(view, "", PropertyAccess::Index);
        self.require_property_receiver(recv.clone());
        self.closure_call(Callee::Bound { witness: recv, view, slot }, vec![key], 1, Ty::Unknown, Repr::F64)
    }

    pub(in crate::build) fn view_index_set(&mut self, recv: Operand, view: u32, key: Operand, value: Operand) {
        let slot = self.view_property_slot(view, "", PropertyAccess::IndexWrite);
        self.require_property_receiver(recv.clone());
        let rv = self.closure_call(Callee::Bound { witness: recv, view, slot }, vec![key, value], 2, Ty::Void, Repr::F64);
        self.emit(StmtKind::Eval(rv));
    }

    pub(in crate::build) fn view_index_delete(&mut self, recv: Operand, view: u32, key: Operand) -> RValue {
        let slot = self.view_property_slot(view, "", PropertyAccess::IndexDelete);
        self.require_property_receiver(recv.clone());
        self.closure_call(Callee::Bound { witness: recv, view, slot }, vec![key], 1, Ty::Bool, Repr::Int)
    }

    pub(in crate::build) fn view_index_has(&mut self, recv: Operand, view: u32, key: Operand, inherited: bool) -> RValue {
        let slot = self.view_property_slot(view, "", PropertyAccess::Has(inherited));
        self.require_property_receiver(recv.clone());
        let rv = self.closure_call(Callee::Bound { witness: recv, view, slot }, vec![key], 1, Ty::Num, Repr::Int);
        let present = self.into_temp(rv, Ty::Num, Repr::Int);
        RValue::Binary(BinOp::Ne, present, Operand::Const(Const::Int(0)))
    }

    pub(in crate::build) fn view_property_set(&mut self, recv: Operand, view: u32, name: &str, value: Operand) {
        let slot = self.view_property_slot(view, name, PropertyAccess::Write);
        self.require_property_receiver(recv.clone());
        let rv = self.closure_call(Callee::Bound { witness: recv, view, slot }, vec![value], 1, Ty::Void, Repr::F64);
        self.emit(StmtKind::Eval(rv));
    }

    /// Request erasure only for views that actually cross this boundary.
    /// Tables created later pick up the same request in ensure_witness_table.
    pub(in crate::build) fn erase_view(&mut self, shape: u32) {
        if !self.erased_views.insert(shape) { return; }
        if self.defer_witnesses {
            return;
        }
        let tables = self.tables_of_view(shape);
        for symbol in tables { self.ensure_witness_value(&symbol); }
    }

    fn ensure_witness_value(&mut self, symbol: &str) {
        let forgiving = self.forgiving_witnesses.contains(symbol);
        let table = self.witnesses.get_mut(symbol).expect("registered witness");
        if table.value.is_some() { return; }
        let receiver = table.receiver.clone();
        if let Some(shared) = self.shared_vt_values.get(&receiver).cloned() {
            self.witnesses.get_mut(symbol).expect("registered witness").value = Some(shared);
            return;
        }
        let saved_announce = self.announce;
        let refusals_before = self.refusals.len();
        if forgiving {
            self.announce = false;
        }
        let name = format!("vt.value.{}", self.shared_vt_values.len());
        self.shared_vt_values.insert(receiver.clone(), name.clone());
        self.witnesses.get_mut(symbol).expect("registered witness").value = Some(name.clone());
        // Reuse normal return conversion and ownership, including erasure of
        // nested views. Register first because those requests can recur.
        let saved = self.swap_out();
        let target = crate::ty::FnTy::new(Vec::new(), Ty::Unknown);
        let (data, _, _) = self.start_adapter_body(&name, &target, receiver.clone(), None);
        self.body.small = true;
        let mut body = self.finish_adapter_body(
            RValue::Use(Operand::Copy(Place::Local(data))),
            receiver.clone(), Repr::F64, &Ty::Unknown,
        );
        body.small = true;
        self.swap_in(saved);
        if forgiving {
            self.announce = saved_announce;
        }
        if forgiving && self.refusals.len() > refusals_before {
            self.refusals.truncate(refusals_before);
            self.refused = None;
            self.shared_vt_values.remove(&receiver);
            let stub = self.shared_refusal_stub(&target);
            self.witnesses.get_mut(symbol).expect("registered witness").value = Some(stub);
        } else {
            self.extra.push(body);
        }
    }

    /// The entry that reads one data member off the value a witness
    /// carries, answering it as the member's type in the view.
    /// The entry that writes or prints the value a witness carries, as the
    /// value's own type.
    fn witness_walk(&mut self, symbol: &str, receiver: &Ty, access: PropertyAccess) -> R<Body> {
        let names = Ty::Array(Arc::new(Ty::Str));
        let ret = if access == PropertyAccess::Keys { names.clone() } else { Ty::Void };
        let target = crate::ty::FnTy::new(Vec::new(), ret);
        let (data, _, _) = self.start_adapter_body(symbol, &target, receiver.clone(), None);
        let recv = Operand::Copy(Place::Local(data));
        let span = self.span;
        if access == PropertyAccess::Keys {
            let keys = self.own_keys(&recv, receiver, span)?;
            return Ok(self.finish_adapter_body(RValue::Use(keys), names.clone(), Repr::F64, &names));
        }
        match access {
            PropertyAccess::Json => {
                let w = self.rt_call("ts_json_active", vec![], Ty::Undef, Repr::F64);
                let w = self.into_temp(w, Ty::Undef, Repr::F64);
                let compact = std::mem::replace(&mut self.json_compact, false);
                let written = self.json_write(&w, recv, receiver, Repr::F64, span);
                self.json_compact = compact;
                written?;
            }
            PropertyAccess::Inspect => self.ins_one(recv, receiver, Repr::F64)?,
            _ => unreachable!("only the two walks are built here"),
        }
        Ok(self.finish_adapter_body(RValue::Use(Operand::Const(Const::Undef)), Ty::Void, Repr::Int, &Ty::Void))
    }

    /// The own property names of the value a view holds, which are the
    /// value's and not the view's.
    pub(in crate::build) fn view_keys(&mut self, recv: Operand, view: u32) -> RValue {
        let slot = self.view_property_slot(view, "", PropertyAccess::Keys);
        self.require_property_receiver(recv.clone());
        self.closure_call(Callee::Bound { witness: recv, view, slot }, Vec::new(), 0, Ty::Array(Arc::new(Ty::Str)), Repr::F64)
    }

    /// Writes or prints a view as the value it holds, through the entry each
    /// of the view's tables carries for it.
    pub(in crate::build) fn view_walk(&mut self, recv: Operand, view: u32, access: PropertyAccess) {
        let slot = self.view_property_slot(view, "", access);
        self.require_property_receiver(recv.clone());
        let rv = self.closure_call(Callee::Bound { witness: recv, view, slot }, Vec::new(), 0, Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
    }

    fn witness_present(&mut self, symbol: &str, receiver: &Ty, member: &str) -> R<Body> {
        let target = crate::ty::FnTy::new(Vec::new(), Ty::Bool);
        let (data, _, _) = self.start_adapter_body(symbol, &target, receiver.clone(), None);
        let recv = Operand::Copy(Place::Local(data));
        let held = self.a.data_member(receiver, member).or_else(|| {
            (self.a.bound_method(receiver, member).is_none()
                && matches!(receiver.inner(), Ty::Fn(_) | Ty::Unknown | Ty::Iface(_)))
            .then_some(Ty::Unknown)
        });
        let rv = match (held, receiver.inner()) {
            (Some(held), _) => {
                let (rv, ty, repr) = self.member_value(recv, receiver, member, &held)?;
                let value = self.materialise(rv, ty.clone(), repr);
                let absent = self.is_nullish(value, &ty);
                RValue::Unary(UnOp::Not, absent)
            }
            (None, Ty::Shape(shape)) if self.may_hold_rest(*shape) && self.a.bound_method(receiver, member).is_none() => {
                let key = Operand::Const(Const::Str(self.intern(member)));
                let value = self.rest_value(&recv, *shape, key)?;
                let absent = self.is_nullish(value, &Ty::Unknown);
                RValue::Unary(UnOp::Not, absent)
            }
            (None, Ty::Class(c))
                if (crate::infer::class_rest_slot(self.a, c).is_some()
                    || self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some()))
                    && self.a.bound_method(receiver, member).is_none() =>
            {
                let key = Operand::Const(Const::Str(self.intern(member)));
                let has_rest = crate::infer::class_rest_slot(self.a, c).is_some();
                let has_ip = self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some());
                let value = if has_rest && has_ip {
                    let in_rest = self.class_rest_has(&recv, c, key.clone())?;
                    let (rest_bb, proto_bb, join_bb) = (self.fresh(), self.fresh(), self.fresh());
                    let res = self.temp(Ty::Unknown, Repr::F64);
                    self.terminate(Term::If { cond: in_rest, then: rest_bb, else_: proto_bb });
                    self.start(rest_bb);
                    let rv = self.class_rest_get(&recv, c, key.clone())?;
                    self.emit(StmtKind::Assign(Place::Local(res), RValue::Use(rv)));
                    self.terminate(Term::Goto(join_bb));
                    self.start(proto_bb);
                    let pv = self.class_instance_proto_get(&recv, c, key)?;
                    self.emit(StmtKind::Assign(Place::Local(res), RValue::Use(pv)));
                    self.terminate(Term::Goto(join_bb));
                    self.start(join_bb);
                    Operand::Copy(Place::Local(res))
                } else if has_rest {
                    self.class_rest_get(&recv, c, key)?
                } else {
                    self.class_instance_proto_get(&recv, c, key)?
                };
                let absent = self.is_nullish(value, &Ty::Unknown);
                RValue::Unary(UnOp::Not, absent)
            }
            (None, Ty::Dict(_)) if self.a.bound_method(receiver, member).is_none() => {
                let key = Operand::Const(Const::Str(self.intern(member)));
                let value = self.record_value(recv, key);
                let value = self.into_temp(value, Ty::Unknown, Repr::F64);
                let absent = self.is_nullish(value, &Ty::Unknown);
                RValue::Unary(UnOp::Not, absent)
            }
            // A class's method may be declared and not implemented, or be
            // one the instance was given in place of it.
            (None, Ty::Class(cls)) if self.a.classes.get(cls).is_some_and(|ci| ci.methods.contains_key(member)) => {
                let cls = cls.clone();
                RValue::Use(self.method_present(&cls, member, recv)?)
            }
            (None, _) => RValue::Use(Operand::Const(Const::Bool(self.a.bound_method(receiver, member).is_some()))),
        };
        Ok(self.finish_adapter_body(rv, Ty::Bool, Repr::Int, &Ty::Bool))
    }

    fn witness_delete(&mut self, symbol: &str, receiver: &Ty, member: &str) -> R<Body> {
        let target = crate::ty::FnTy::new(Vec::new(), Ty::Void);
        let (data, _, _) = self.start_adapter_body(symbol, &target, receiver.clone(), None);
        self.member_delete(Operand::Copy(Place::Local(data)), receiver, member)?;
        self.terminate(Term::Return(None));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn witness_index_write(&mut self, symbol: &str, receiver: &Ty) -> R<Body> {
        let target = crate::ty::FnTy::new(vec![Ty::Str, Ty::Unknown], Ty::Void);
        let (data, taken, _) = self.start_adapter_body(symbol, &target, receiver.clone(), None);
        let recv = Operand::Copy(Place::Local(data));
        let key = Operand::Copy(Place::Local(taken[0]));
        let value = Operand::Copy(Place::Local(taken[1]));
        match receiver.inner().clone() {
            Ty::Iface(inner) => {
                self.view_index_set(recv, inner, key, value);
            }
            Ty::Dict(v) => {
                let held = (*v).clone();
                let stored = if matches!(held, Ty::Unknown | Ty::Any) {
                    value
                } else {
                    let (rv, _, _) = self.adapt_one(RValue::Use(value), Ty::Unknown, &held, Repr::F64);
                    self.materialise(rv, held, Repr::F64)
                };
                self.dict_set(recv, key, stored);
            }
            Ty::Class(c) if crate::infer::class_rest_slot(self.a, &c).is_some() => {
                self.store_named(&recv, &FieldOwner::Class(c), key, value, self.span)?;
            }
            Ty::Shape(s) if crate::infer::shape_rest_slot(self.a, s).is_some() => {
                self.store_named(&recv, &FieldOwner::Shape(s), key, value, self.span)?;
            }
            Ty::Unknown | Ty::Any => {
                self.unknown_member_write(&recv, key, value, self.span)?;
            }
            Ty::Fn(_) => {
                let call = self.rt_call(
                    "ts_function_property_set",
                    vec![recv, key, value, Operand::Const(Const::ElemOps(Ty::Unknown))],
                    Ty::Void,
                    Repr::Int,
                );
                self.emit(StmtKind::Eval(call));
            }
            _ => {}
        }
        self.terminate(Term::Return(None));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn witness_index_delete(&mut self, symbol: &str, receiver: &Ty) -> R<Body> {
        let target = crate::ty::FnTy::new(vec![Ty::Str], Ty::Bool);
        let (data, taken, _) = self.start_adapter_body(symbol, &target, receiver.clone(), None);
        let recv = Operand::Copy(Place::Local(data));
        let key = Operand::Copy(Place::Local(taken[0]));
        let rv = match receiver.inner().clone() {
            Ty::Iface(inner) => self.view_index_delete(recv, inner, key),
            Ty::Dict(_) => {
                let del = self.rt_call("ts_map_delete", vec![recv, Operand::Const(Const::F64(0)), key], Ty::Bool, Repr::Int);
                self.emit(StmtKind::Eval(del));
                RValue::Use(Operand::Const(Const::Bool(true)))
            }
            Ty::Class(c) if crate::infer::class_rest_slot(self.a, &c).is_some() => {
                self.class_rest_delete(&recv, &c, key)?;
                RValue::Use(Operand::Const(Const::Bool(true)))
            }
            Ty::Shape(s) if crate::infer::shape_rest_slot(self.a, s).is_some() => {
                self.rest_delete(&recv, s, key)?;
                RValue::Use(Operand::Const(Const::Bool(true)))
            }
            _ => RValue::Use(Operand::Const(Const::Bool(true))),
        };
        Ok(self.finish_adapter_body(rv, Ty::Bool, Repr::Int, &Ty::Bool))
    }

    /// `delete o.member` on a value of a known type. A view asks the table
    /// of whatever it holds; a layout or a class clears the field and its
    /// presence bit; a property the type does not declare goes out of the
    /// record the value keeps of those. A value with no such property of
    /// its own has nothing to remove, which is what node finds as well.
    pub(in crate::build) fn member_delete(&mut self, recv: Operand, receiver: &Ty, member: &str) -> R<()> {
        match receiver.inner() {
            Ty::Iface(view) => {
                let slot = self.view_property_slot(*view, member, PropertyAccess::Delete);
                self.require_property_receiver(recv.clone());
                let rv = self.closure_call(Callee::Bound { witness: recv, view: *view, slot }, Vec::new(), 0, Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
            Ty::Shape(_) | Ty::Class(_) if self.a.data_member(receiver, member).is_some() => {
                let Some(base) = recv.local() else {
                    return err(self.file, self.span, "this `delete` target is not supported yet in the MIR builder");
                };
                let (place, held, repr) = self.field_place(base, receiver, member, self.span)?;
                let Place::Field { index, owner, .. } = &place else { unreachable!("a field's place") };
                let tracked = self.presence_of(owner).is_some() && match owner {
                    FieldOwner::Shape(shape) => self.a.shapes[*shape as usize].fields[*index as usize].may_be_absent(),
                    FieldOwner::Class(class) => self.a.classes[class].fields[*index as usize].may_be_absent(),
                    _ => false,
                };
                if !tracked {
                    return err(self.file, self.span, format!(
                        "`{member}` is deleted through a view of `{}`, which declares it as always there",
                        self.a.show(receiver)));
                }
                self.clear_property(place, &held, repr);
            }
            Ty::Shape(shape) if self.may_hold_rest(*shape) => {
                let key = Operand::Const(Const::Str(self.intern(member)));
                self.rest_delete(&recv, *shape, key)?;
            }
            Ty::Class(class) if crate::infer::class_rest_slot(self.a, class).is_some() => {
                let key = Operand::Const(Const::Str(self.intern(member)));
                self.class_rest_delete(&recv, class, key)?;
            }
            Ty::Dict(_) => {
                let key = Operand::Const(Const::Str(self.intern(member)));
                let rv = self.rt_call("ts_map_delete", vec![recv, Operand::Const(Const::F64(0)), key], Ty::Bool, Repr::Int);
                self.emit(StmtKind::Eval(rv));
            }
            _ => {}
        }
        Ok(())
    }

    /// A view read into a layout of data members, through the entry each of
    /// the view's tables carries for that layout.
    pub(in crate::build) fn view_layout(&mut self, recv: Operand, view: u32, target: u32) -> (RValue, Ty, Repr) {
        let slot = self.view_property_slot(view, "", PropertyAccess::Layout(target));
        let want = self.a.shape_ty(target);
        let rv = self.closure_call(Callee::Bound { witness: recv, view, slot }, Vec::new(), 0, want.clone(), Repr::F64);
        (rv, want, Repr::F64)
    }

    /// The value a witness carries, as the layout that code compiled for
    /// another type reads it at: `run(ctx: Context<Args>)` handed the
    /// `Context<Record<string, Arg>>` its caller built.
    ///
    /// Which value is behind a view is the table's to know, so what would be
    /// a search over every boxed type as the program runs is one entry a
    /// receiver, written knowing it. The layout itself is handed over as it
    /// is. The view's own layout is read a field at a time, a literal
    /// written at a view being built at it, and so is a layout or a class
    /// the program boxes, which is what an `unknown` holding one is read
    /// from. Anything else is not the type the code named, and stops there.
    fn witness_layout(&mut self, symbol: &str, receiver: &Ty, _view: u32, target: u32) -> R<Body> {
        let want = self.a.shape_ty(target);
        let signature = crate::ty::FnTy::new(Vec::new(), want.clone());
        let (data, _, _) = self.start_adapter_body(symbol, &signature, receiver.clone(), None);
        let recv = Operand::Copy(Place::Local(data));
        let reads = match receiver.inner() {
            Ty::Shape(own) if self.a.same_shape_layout(*own, target) => {
                return Ok(self.finish_adapter_body(RValue::Use(recv), want.clone(), Repr::F64, &want));
            }
            Ty::Iface(_) | Ty::Unknown | Ty::Any => {
                let (rv, ty, repr) = self.convert(RValue::Use(recv), receiver.clone(), Repr::F64, &want, Repr::F64);
                return Ok(self.finish_adapter_body(rv, ty, repr, &want));
            }
            Ty::Shape(_) | Ty::Class(_) => true,
            _ => false,
        };
        if reads && self.reads_into(receiver.inner(), target) {
            let built = self.object_shape(&recv, receiver.inner(), target)?;
            return Ok(self.finish_adapter_body(RValue::Use(built), want.clone(), Repr::F64, &want));
        }
        // A layout that keeps what its type does not declare, read at one
        // naming more than it declares: `Object.assign` put the rest there.
        // Each member is what the value has under that name, its own or
        // kept past its type.
        if let Ty::Shape(own) = receiver.inner().clone()
            && self.may_hold_rest(own)
        {
            let built = self.shape_from(target, None, |b, field| {
                if let Some(held) = b.a.data_member(receiver, &field.name) {
                    let (rv, t, _r) = b.member_value(recv.clone(), receiver, &field.name, &held)?;
                    let (rv, ty, repr) = b.adapt_one(rv, t, &field.ty, field.repr);
                    return Ok((b.materialise(rv, ty.clone(), repr), ty, repr));
                }
                let key = Operand::Const(Const::Str(b.intern(&field.name)));
                let value = b.rest_value(&recv, own, key)?;
                Ok((value, Ty::Unknown, Repr::F64))
            })?;
            return Ok(self.finish_adapter_body(RValue::Use(built), want.clone(), Repr::F64, &want));
        }
        if let Ty::Class(c) = receiver.inner().clone()
            && self.a.classes.get(&c).is_some_and(|ci| ci.instance_proto.is_some())
        {
            let built = self.shape_from(target, None, |b, field| {
                if let Some(held) = b.a.data_member(receiver, &field.name) {
                    let (rv, t, _r) = b.member_value(recv.clone(), receiver, &field.name, &held)?;
                    let (rv, ty, repr) = b.adapt_one(rv, t, &field.ty, field.repr);
                    return Ok((b.materialise(rv, ty.clone(), repr), ty, repr));
                }
                let key = Operand::Const(Const::Str(b.intern(&field.name)));
                let value = b.class_instance_proto_get(&recv, &c, key)?;
                Ok((value, Ty::Unknown, Repr::F64))
            })?;
            return Ok(self.finish_adapter_body(RValue::Use(built), want.clone(), Repr::F64, &want));
        }
        if let Ty::Dict(v) = receiver.inner().clone() {
            let built = self.shape_from(target, None, |b, field| {
                let key = Operand::Const(Const::Str(b.intern(&field.name)));
                if matches!(v.inner(), Ty::Unknown | Ty::Any) {
                    let rv = b.record_value(recv.clone(), key);
                    let value = b.materialise(rv, Ty::Unknown, Repr::F64);
                    return Ok((value, Ty::Unknown, Repr::F64));
                }
                let held = (*v).clone().opt();
                let rv = b.dict_get(recv.clone(), key, &v, held.clone(), Repr::F64);
                let (rv, ty, repr) = b.adapt_one(rv, held, &field.ty, field.repr);
                Ok((b.materialise(rv, ty.clone(), repr), ty, repr))
            })?;
            return Ok(self.finish_adapter_body(RValue::Use(built), want.clone(), Repr::F64, &want));
        }
        if matches!(receiver.inner(), Ty::Fn(_)) {
            let built = self.shape_from(target, None, |b, field| {
                let (rv, ty, _repr) = b.member_value(recv.clone(), receiver, &field.name, &field.ty)?;
                let (rv, ty, repr) = b.adapt_one(rv, ty, &field.ty, field.repr);
                Ok((b.materialise(rv, ty.clone(), repr), ty, repr))
            })?;
            return Ok(self.finish_adapter_body(RValue::Use(built), want.clone(), Repr::F64, &want));
        }
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn witness_getter(
        &mut self, symbol: &str, receiver: &Ty, member: &str, held: Option<&Ty>, want: &Ty,
    ) -> R<Body> {
        let target = crate::ty::FnTy::new(Vec::new(), want.clone());
        let (data, _, _) = self.start_adapter_body(symbol, &target, receiver.clone(), None);
        let recv = Operand::Copy(Place::Local(data));
        let (rv, ty, repr) = match (held, receiver.inner()) {
            // A member the layout declares as always there and a `delete`
            // through a view may have removed: the layout's bit says which,
            // and the view's type has `undefined` to answer with.
            (Some(held), Ty::Shape(shape)) if self.removable(*shape, member) && Self::admits_undefined(want) => {
                let Some(base) = recv.local() else { unreachable!("an adapter's receiver is a local") };
                let owner = FieldOwner::Shape(*shape);
                let (index, _) = self.a.shapes[*shape as usize].field(member).expect("a removable member");
                let out = self.temp(want.clone(), Repr::F64);
                let (there, gone, join) = (self.fresh(), self.fresh(), self.fresh());
                let present = self.is_present(base, &owner, index as u32).expect("a removable member has a bit");
                self.terminate(Term::If { cond: present, then: there, else_: gone });
                self.start(there);
                let (rv, ty, _repr) = self.member_value(recv, receiver, member, held)?;
                let (rv, _, _) = self.adapt_one(rv, ty, want, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(gone);
                let (rv, _, _) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, want, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(join);
                (RValue::Use(Operand::Copy(Place::Local(out))), want.clone(), Repr::F64)
            }
            (Some(held), _) if *held == Ty::Void && !matches!(want, Ty::Void | Ty::Never) => {
                let (rv, ty, repr) = self.member_value(recv, receiver, member, held)?;
                self.into_temp(rv, ty, repr);
                (RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64)
            }
            (Some(held), _) => self.member_value(recv, receiver, member, held)?,
            // A member the value's layout does not declare is one the value
            // may still have, where it was read out of a document.
            (None, Ty::Shape(shape)) if self.may_hold_rest(*shape) => {
                let key = Operand::Const(Const::Str(self.intern(member)));
                let value = self.rest_value(&recv, *shape, key)?;
                (RValue::Use(value), Ty::Unknown, Repr::F64)
            }
            (None, Ty::Class(c))
                if crate::infer::class_rest_slot(self.a, c).is_some()
                    || self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some()) =>
            {
                let key = Operand::Const(Const::Str(self.intern(member)));
                let has_rest = crate::infer::class_rest_slot(self.a, c).is_some();
                let has_ip = self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some());
                let value = if has_rest && has_ip {
                    let in_rest = self.class_rest_has(&recv, c, key.clone())?;
                    let (rest_bb, proto_bb, join_bb) = (self.fresh(), self.fresh(), self.fresh());
                    let res = self.temp(Ty::Unknown, Repr::F64);
                    self.terminate(Term::If { cond: in_rest, then: rest_bb, else_: proto_bb });
                    self.start(rest_bb);
                    let rv = self.class_rest_get(&recv, c, key.clone())?;
                    self.emit(StmtKind::Assign(Place::Local(res), RValue::Use(rv)));
                    self.terminate(Term::Goto(join_bb));
                    self.start(proto_bb);
                    let pv = self.class_instance_proto_get(&recv, c, key)?;
                    self.emit(StmtKind::Assign(Place::Local(res), RValue::Use(pv)));
                    self.terminate(Term::Goto(join_bb));
                    self.start(join_bb);
                    Operand::Copy(Place::Local(res))
                } else if has_rest {
                    self.class_rest_get(&recv, c, key)?
                } else {
                    self.class_instance_proto_get(&recv, c, key)?
                };
                (RValue::Use(value), Ty::Unknown, Repr::F64)
            }
            // A record's members are its keys, the name a key like any
            // other, read at what the record holds.
            // A key the record lacks is `undefined`, which the view's member
            // always admits; one it holds is converted, and stops where the
            // view's type says the record cannot hold it.
            (None, Ty::Dict(v))
                if matches!(v.inner(), Ty::Unknown | Ty::Any)
                    || (crate::ty::describable(v) && crate::rt::any_kind(v.inner(), false) != 9) =>
            {
                let key = Operand::Const(Const::Str(self.intern(member)));
                (self.record_value(recv, key), Ty::Unknown, Repr::F64)
            }
            (None, Ty::Dict(v)) => {
                let key = Operand::Const(Const::Str(self.intern(member)));
                let held = (**v).clone().opt();
                let rv = self.dict_get(recv.clone(), key.clone(), v, held.clone(), Repr::F64);
                let read = self.materialise(rv, held.clone(), Repr::F64);
                let out = self.temp(want.clone(), Repr::F64);
                let (gone, there, join) = (self.fresh(), self.fresh(), self.fresh());
                let absent = self.is_nullish(read.clone(), &held);
                self.terminate(Term::If { cond: absent, then: gone, else_: there });
                self.start(gone);
                let proto_rv = self.record_value(recv, key);
                let (rv, _, _) = self.adapt_one(proto_rv, Ty::Unknown, want, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(there);
                let (rv, t, r) = self.convert(RValue::Use(read), held, Repr::F64, v, Repr::F64);
                let value = self.materialise(rv, t, r);
                let (rv, _, _) = self.adapt_one(RValue::Use(value), (**v).clone(), want, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
                self.start(join);
                (RValue::Use(Operand::Copy(Place::Local(out))), want.clone(), Repr::F64)
            }
            (None, _) => (RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64),
        };
        Ok(self.finish_adapter_body(rv, ty, repr, want))
    }

    /// Whether a layout keeps a presence bit for a member its type says is
    /// always there: `Infer::admit_deletions` marked it.
    fn removable(&self, shape: u32, member: &str) -> bool {
        crate::infer::shape_tracks_presence(self.a, shape)
            && self.a.shapes[shape as usize].field(member).is_some_and(|(_, f)| {
                f.optional && !Self::admits_undefined(&f.ty)
            })
    }

    fn admits_undefined(ty: &Ty) -> bool {
        matches!(ty, Ty::Unknown | Ty::Any | Ty::Undef) || ty.nullish().is_some_and(|n| n.undef)
    }

    /// The entry that writes a member the value's layout does not declare,
    /// which goes with the properties the value has past its type.
    fn witness_rest_setter(&mut self, symbol: &str, receiver: &Ty, shape: u32, member: &str, want: &Ty) -> R<Body> {
        let target = crate::ty::FnTy::new(vec![want.clone()], Ty::Void);
        let (data, taken, _) = self.start_adapter_body(symbol, &target, receiver.clone(), None);
        let recv = Operand::Copy(Place::Local(data));
        let value = Operand::Copy(Place::Local(taken[0]));
        let (rv, _, _) = self.adapt_one(RValue::Use(value), want.clone(), &Ty::Unknown, Repr::F64);
        let value = self.materialise(rv, Ty::Unknown, Repr::F64);
        let key = Operand::Const(Const::Str(self.intern(member)));
        self.store_named(&recv, &FieldOwner::Shape(shape), key, value, self.span)?;
        self.terminate(Term::Return(None));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn witness_class_rest_setter(&mut self, symbol: &str, receiver: &Ty, class: &str, member: &str, want: &Ty) -> R<Body> {
        let target = crate::ty::FnTy::new(vec![want.clone()], Ty::Void);
        let (data, taken, _) = self.start_adapter_body(symbol, &target, receiver.clone(), None);
        let recv = Operand::Copy(Place::Local(data));
        let value = Operand::Copy(Place::Local(taken[0]));
        let (rv, _, _) = self.adapt_one(RValue::Use(value), want.clone(), &Ty::Unknown, Repr::F64);
        let value = self.materialise(rv, Ty::Unknown, Repr::F64);
        let key = Operand::Const(Const::Str(self.intern(member)));
        let rest = self.open_class_rest(&recv, class)?;
        self.dict_set(rest, key, value);
        self.terminate(Term::Return(None));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// The entry that writes a member into a record behind a view: the
    /// record's entry under that name.
    fn witness_record_setter(&mut self, symbol: &str, receiver: &Ty, member: &str, want: &Ty) -> R<Body> {
        let target = crate::ty::FnTy::new(vec![want.clone()], Ty::Void);
        let (data, taken, _) = self.start_adapter_body(symbol, &target, receiver.clone(), None);
        let recv = Operand::Copy(Place::Local(data));
        let value = Operand::Copy(Place::Local(taken[0]));
        let held = match receiver.inner() {
            Ty::Dict(v) => (**v).clone(),
            _ => Ty::Unknown,
        };
        let (rv, _, _) = self.adapt_one(RValue::Use(value), want.clone(), &held, Repr::F64);
        let value = self.materialise(rv, held, Repr::F64);
        let key = Operand::Const(Const::Str(self.intern(member)));
        self.dict_set(recv, key, value);
        self.terminate(Term::Return(None));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// The layout a view's value was made at, where that one keeps what its
    /// type does not declare and so has a place for a member it lacks.
    fn rest_receiver(&self, receiver: &Ty) -> Option<u32> {
        match receiver.inner() {
            Ty::Shape(shape) if crate::infer::shape_rest_slot(self.a, *shape).is_some() => Some(*shape),
            _ => None,
        }
    }

    /// The entry that reads a method off the value a witness carries as a
    /// value: JavaScript's `m.hit`, which is the method looked up on the object
    /// and called later with no receiver. The closure holds the object for the
    /// lookup and nothing for `this`. A body that reads its receiver throws in
    /// node where it does, so reading one of those is refused by name.
    fn witness_unbound(&mut self, symbol: &str, receiver: &Ty, member: &str, want: &Ty, this: MethodThis) -> R<Body> {
        let Ty::Class(cls) = receiver.inner().clone() else {
            // A table is written for every type a view may stand over, so this
            // entry exists wherever the view does and runs only where such a
            // value reaches it. There it stops by name rather than the whole
            // program refusing to compile for a read nothing may make.
            let target = crate::ty::FnTy::new(Vec::new(), want.clone());
            self.start_adapter_body(symbol, &target, receiver.clone(), None);
            let text = format!(
                "`{member}` read as a value off a `{}` is a builtin method with no receiver, which this compiler does not build",
                self.a.show(receiver)
            );
            let message = Operand::Const(Const::Str(self.intern(&text)));
            let thrown = self.rt_call("ts_type_error", vec![message], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(thrown));
            self.terminate(Term::Unreachable);
            return Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))));
        };
        let target = crate::ty::FnTy::new(Vec::new(), want.clone());
        let (data, _, _) = self.start_adapter_body(symbol, &target, receiver.clone(), None);
        let looked_up = Operand::Copy(Place::Local(data));
        let span = self.span;
        let (rv, ty, repr) = self.class_method_value(&cls, member, looked_up, want, Repr::F64, span, this)?;
        Ok(self.finish_adapter_body(rv, ty, repr, want))
    }

    /// `o.m` as a value for a method `o`'s class has: the function the
    /// instance holds under the name where it may hold one, and the
    /// prototype's otherwise.
    pub(in crate::build) fn class_method_value(
        &mut self, cls: &str, member: &str, o: Operand, want: &Ty, wr: Repr, span: Span, this: MethodThis,
    ) -> R<(RValue, Ty, Repr)> {
        if self.a.classes.get(cls).is_some_and(|info| info.own_slot(member).is_some()) {
            return self.own_or_method(cls, member, o, want, wr, span, this);
        }
        if !self.own_slot_holders(cls, member).is_empty() {
            return self.own_or_method_below(cls, member, o, want, wr, span, this);
        }
        let (rv, t, _r) = self.method_or_absent(cls, member, o, this)?;
        Ok(self.adapt_one(rv, t, want, wr))
    }

    /// `o.m` as a value where `m` is a method of `o`'s class: a closure over
    /// the object for the lookup and nothing for `this`, which is what
    /// JavaScript calls a method read off its object with. A body that reads
    /// its receiver throws in node where it does, so one is refused by name.
    pub(in crate::build) fn unbound_method(&mut self, cls: &str, member: &str, looked_up: Operand, this: MethodThis) -> R<(RValue, Ty, Repr)> {
        let bound = self.a.bound_methods.get(&(cls.to_string(), member.to_string())).cloned();
        let actual = bound.as_deref().unwrap_or(member);
        let Some(sig) = self.a.classes.get(cls).and_then(|ci| ci.methods.get(actual)).cloned() else {
            return err(self.file, self.span, format!("`{cls}` has no method `{member}`"));
        };
        let env_shape = self.bound_env(cls);
        // A body that reads its receiver takes the one the call names, which
        // is `undefined` where it names none.
        let length = self.method_decls.get(&sig.ll_name).map_or(sig.params.len() as u32, |d| Self::js_length(&d.def.value.params));
        let kind = Self::fn_kind(sig.is_async, sig.is_generator);
        if this == MethodThis::Object {
            let func = self.bound_thunk(cls, actual, &sig, env_shape)?;
            self.record_fn_meta(&func, member, length, kind, None);
            let closure = RValue::Closure {
                func,
                env: vec![looked_up.clone(), looked_up],
                env_shape,
                kind: ClosureKind::Fresh,
                function_kind: crate::ty::FunctionKind::NonConstructor,
            };
            return Ok((closure, Ty::Fn(Arc::new(sig.as_value())), Repr::F64));
        }
        if !self.a.receiver_readers(cls, actual).is_empty() {
            let func = self.detachable_thunk(cls, actual, &sig, env_shape)?;
            self.record_fn_meta(&func, member, length, kind, None);
            let closure = RValue::Closure {
                func,
                env: vec![looked_up, Operand::Const(Const::Null)],
                env_shape,
                kind: ClosureKind::Fresh,
                function_kind: crate::ty::FunctionKind::NonConstructor,
            };
            let mut value = sig.as_value();
            value.this_param = Some(Arc::new(Ty::Class(cls.to_string())));
            return Ok((closure, Ty::Fn(Arc::new(value)), Repr::F64));
        }
        let func = self.bound_thunk(cls, actual, &sig, env_shape)?;
        self.record_fn_meta(&func, member, length, kind, None);
        let closure = RValue::Closure {
            func,
            env: vec![looked_up, Operand::Const(Const::Null)],
            env_shape,
            kind: ClosureKind::Fresh,
            function_kind: crate::ty::FunctionKind::NonConstructor,
        };
        Ok((closure, Ty::Fn(Arc::new(sig.as_value())), Repr::F64))
    }

    /// `o.m` as a value where the instance may hold a function of its own
    /// under `m`: that one where it does, the prototype's where it does not.
    pub(in crate::build) fn own_or_method(
        &mut self, cls: &str, member: &str, o: Operand, want: &Ty, wr: Repr, span: Span, this: MethodThis,
    ) -> R<(RValue, Ty, Repr)> {
        let Some((slot, held)) = self.a.classes.get(cls).and_then(|ci| ci.own_slot(member)).map(|(i, f)| (i as u32, f.ty.clone())) else {
            return err(self.file, span, format!("`{cls}` keeps no slot for `{member}`"));
        };
        let class = Ty::Class(cls.to_string());
        let Some(base) = o.local().or_else(|| self.into_temp(RValue::Use(o.clone()), class, Repr::F64).local()) else {
            return err(self.file, span, format!("`{member}` read off a value with no place to read it from"));
        };
        let own = self.into_temp(
            RValue::Load(Place::Field { base, index: slot, owner: FieldOwner::Class(cls.to_string()) }),
            held.clone(),
            Repr::F64,
        );
        let absent = self.into_temp(RValue::Binary(BinOp::Eq, own.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        let out = self.temp(want.clone(), wr);
        let (proto, given, done) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: absent, then: proto, else_: given });
        self.start(given);
        let present = held.inner().clone();
        let own = self.into_temp(RValue::Use(own), present.clone(), Repr::F64);
        let (rv, _, _) = self.convert(RValue::Use(own), present, Repr::F64, want, wr);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(done));
        self.start(proto);
        let (rv, t, r) = self.method_or_absent(cls, member, Operand::Copy(Place::Local(base)), this)?;
        let (rv, _, _) = self.convert(rv, t, r, want, wr);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(done));
        self.start(done);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), want.clone(), wr))
    }

    /// The body behind an optional method a class declares and does not
    /// implement, which is what a call reaches on an instance whose class
    /// nothing under it implements it on and which holds none of its own:
    /// node throws there, the property being `undefined`.
    pub(in crate::build) fn absent_method(&mut self, cname: &str, member: &str, sig: &crate::infer::FnSig, _span: Span) -> R<Body> {
        let raw = sig.ll_name.trim_start_matches('@').to_string();
        self.body = Body::new(raw, (sig.ret.clone(), sig.ret_repr));
        self.body.self_class = Some(cname.to_string());
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();
        let this = self.body.new_local(Ty::Class(cname.to_string()), Repr::F64, Some("this".into()));
        self.body.params.push(this);
        for (i, t) in sig.params.iter().enumerate() {
            let repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            let l = self.body.new_local(t.clone(), repr, Some(format!("p{i}")));
            self.body.params.push(l);
        }
        if sig.takes_argc() {
            let l = self.body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
            self.body.params.push(l);
            self.body.argc = Some(l);
        }
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);
        let text = self.intern(&format!("this.{member} is not a function"));
        let rv = self.rt_call("ts_method_absent", vec![Operand::Const(Const::Str(text))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.terminate(Term::Unreachable);
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// `o.m` as a value for an optional method `o`'s class declares without a
    /// body: the method of whichever class under it implements one, where the
    /// instance is of one, and `undefined` otherwise.
    pub(in crate::build) fn method_or_absent(&mut self, cls: &str, member: &str, o: Operand, this: MethodThis) -> R<(RValue, Ty, Repr)> {
        let bound = self.a.bound_methods.get(&(cls.to_string(), member.to_string())).cloned();
        let actual = bound.as_deref().unwrap_or(member);
        let Some(sig) = self.a.classes.get(cls).and_then(|ci| ci.methods.get(actual)).cloned() else {
            return err(self.file, self.span, format!("`{cls}` has no method `{member}`"));
        };
        if !self.a.absent_methods.contains(&sig.ll_name) {
            return self.unbound_method(cls, member, o, this);
        }
        let implements = |k: &str| {
            let k_actual = self
                .a
                .bound_methods
                .get(&(k.to_string(), member.to_string()))
                .map(String::as_str)
                .unwrap_or(member);
            self.a.classes.get(k).and_then(|ci| ci.methods.get(k_actual)).is_some_and(|s| !self.a.absent_methods.contains(&s.ll_name))
        };
        let roots: Vec<String> = self.a.class_order.iter()
            .filter(|k| *k != cls && crate::infer::Infer::derives_from(self.a, k, cls) && implements(k))
            .filter(|k| self.a.classes.get(*k).and_then(|ci| ci.base.clone()).is_none_or(|b| !implements(&b)))
            .cloned()
            .collect();
        let value = Ty::Fn(Arc::new(sig.as_value())).opt_with(crate::ty::Nullish::UNDEF);
        if roots.is_empty() {
            return Ok((RValue::Use(Operand::Const(Const::Undef)), value, Repr::F64));
        }
        let class = Ty::Class(cls.to_string());
        let Some(base) = o.local().or_else(|| self.into_temp(RValue::Use(o.clone()), class, Repr::F64).local()) else {
            return err(self.file, self.span, format!("`{member}` read off a value with no place to read it from"));
        };
        let out = self.temp(value.clone(), Repr::F64);
        let done = self.fresh();
        for root in roots {
            let is = self.into_temp(
                RValue::IsInstance { value: Operand::Copy(Place::Local(base)), base: cls.to_string(), class: root },
                Ty::Bool, Repr::Int,
            );
            let (yes, no) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is, then: yes, else_: no });
            self.start(yes);
            let (rv, t, r) = self.unbound_method(cls, member, Operand::Copy(Place::Local(base)), this)?;
            let (rv, _, _) = self.convert(rv, t, r, &value, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(done));
            self.start(no);
        }
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Undef))));
        self.terminate(Term::Goto(done));
        self.start(done);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), value, Repr::F64))
    }

    /// Whether an instance of `cls` has `member`: the class's own body or one
    /// under it implementing it, or a function the instance was given in
    /// its place. Asked without making the method a value.
    pub(in crate::build) fn method_present(&mut self, cls: &str, member: &str, o: Operand) -> R<Operand> {
        let bound = self.a.bound_methods.get(&(cls.to_string(), member.to_string())).cloned();
        let actual = bound.as_deref().unwrap_or(member);
        let Some(sig) = self.a.classes.get(cls).and_then(|ci| ci.methods.get(actual)).cloned() else {
            return Ok(Operand::Const(Const::Bool(false)));
        };
        let mut holders = self.own_slot_holders(cls, member);
        if self.a.classes.get(cls).is_some_and(|ci| ci.own_slot(member).is_some()) {
            holders.insert(0, cls.to_string());
        }
        if !self.a.absent_methods.contains(&sig.ll_name) {
            return Ok(Operand::Const(Const::Bool(true)));
        }
        let absent = true;
        let class = Ty::Class(cls.to_string());
        let Some(base) = o.local().or_else(|| self.into_temp(RValue::Use(o.clone()), class, Repr::F64).local()) else {
            return err(self.file, self.span, format!("`{member}` asked of a value with no place to read it from"));
        };
        let out = self.temp(Ty::Bool, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(!absent)))));
        let done = self.fresh();
        if absent {
            let implements = |me: &Self, k: &str| {
                me.a.classes.get(k).and_then(|ci| ci.methods.get(member)).is_some_and(|s| !me.a.absent_methods.contains(&s.ll_name))
            };
            let roots: Vec<String> = self.a.class_order.iter()
                .filter(|k| *k != cls && crate::infer::Infer::derives_from(self.a, k, cls) && implements(self, k))
                .filter(|k| self.a.classes.get(*k).and_then(|ci| ci.base.clone()).is_none_or(|b| !implements(self, &b)))
                .cloned()
                .collect();
            for root in roots {
                let is = self.into_temp(
                    RValue::IsInstance { value: Operand::Copy(Place::Local(base)), base: cls.to_string(), class: root },
                    Ty::Bool, Repr::Int,
                );
                let (yes, no) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: is, then: yes, else_: no });
                self.start(yes);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                self.terminate(Term::Goto(done));
                self.start(no);
            }
        }
        for holder in holders {
            let held_class = holder.clone();
            let next = self.fresh();
            let is = if holder == cls {
                Operand::Const(Const::Bool(true))
            } else {
                self.into_temp(
                    RValue::IsInstance { value: Operand::Copy(Place::Local(base)), base: cls.to_string(), class: holder.clone() },
                    Ty::Bool, Repr::Int,
                )
            };
            let ask = self.fresh();
            self.terminate(Term::If { cond: is, then: ask, else_: next });
            self.start(ask);
            let Some((slot, held)) = self.a.classes.get(&held_class).and_then(|ci| ci.own_slot(member)).map(|(i, f)| (i as u32, f.ty.clone())) else {
                return err(self.file, self.span, format!("`{held_class}` keeps no slot for `{member}`"));
            };
            let typed = self.into_temp(RValue::Use(Operand::Copy(Place::Local(base))), Ty::Class(held_class.clone()), Repr::F64);
            let Some(typed) = typed.local() else {
                return err(self.file, self.span, "a slot read needs its receiver in a local");
            };
            let own = self.into_temp(
                RValue::Load(Place::Field { base: typed, index: slot, owner: FieldOwner::Class(held_class) }),
                held,
                Repr::F64,
            );
            let given = self.into_temp(RValue::Binary(BinOp::Ne, own, Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
            let set = self.fresh();
            self.terminate(Term::If { cond: given, then: set, else_: next });
            self.start(set);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
            self.terminate(Term::Goto(done));
            self.start(next);
        }
        self.terminate(Term::Goto(done));
        self.start(done);
        Ok(Operand::Copy(Place::Local(out)))
    }

    /// The table entry for a member `cname` answers in a narrower type than
    /// the table's signature: its body, called at its own type, the answer
    /// converted to the one every call through the table reads.
    pub(in crate::build) fn slot_thunk(&mut self, cname: &str, slot: &crate::infer::VSlot, span: Span) -> R<Body> {
        let root = self.a.slot_root(cname, slot);
        let (Some(base), Some(own), Some(target)) = (
            self.a.slot_sig(&root, slot).cloned(),
            self.a.slot_sig(cname, slot).cloned(),
            self.a.slot_impl_raw(cname, slot),
        ) else {
            return err(self.file, span, format!("`{cname}` has nothing in its table for this member"));
        };
        let (ret, ret_repr) = crate::infer::Analysis::sig_answer(&base);
        let raw = crate::infer::slot_thunk_symbol(cname, slot).trim_start_matches('@').to_string();
        self.body = Body::new(raw, (ret.clone(), ret_repr));
        self.body.self_class = Some(cname.to_string());
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();
        let this = self.body.new_local(Ty::Class(cname.to_string()), Repr::F64, Some("this".into()));
        self.body.params.push(this);
        let mut taken = Vec::new();
        for (i, t) in base.params.iter().enumerate() {
            let repr = base.param_repr.get(i).copied().unwrap_or(Repr::F64);
            let l = self.body.new_local(t.clone(), repr, Some(format!("p{i}")));
            self.body.params.push(l);
            taken.push((l, t.clone(), repr));
        }
        let count = base.takes_argc().then(|| {
            let l = self.body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
            self.body.params.push(l);
            self.body.argc = Some(l);
            l
        });
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);
        // The body is called at its own arity: an override may declare fewer
        // parameters than the table, `destroy(err)` under `destroy(err, cb)`,
        // and on wasm a call with any other count traps.
        let mut args = vec![Operand::Copy(Place::Local(this))];
        for (i, want) in own.params.iter().enumerate() {
            let want_repr = own.param_repr.get(i).copied().unwrap_or(Repr::F64);
            let arg = match taken.get(i) {
                Some((l, t, r)) => {
                    let (rv, ct, cr) = self.convert(RValue::Use(Operand::Copy(Place::Local(*l))), t.clone(), *r, want, want_repr);
                    self.materialise(rv, ct, cr)
                }
                None => zero_of(want, want_repr),
            };
            args.push(arg);
        }
        if own.takes_argc() {
            args.push(match count {
                Some(l) => Operand::Copy(Place::Local(l)),
                None => Operand::Const(Const::Int(taken.len() as i64)),
            });
        }
        let rv = self.call_with(Callee::Static(target), args, ret.clone(), ret_repr);
        self.own_entry_return(rv, &ret, ret_repr, ret_repr);
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// The classes under `cls` that keep a slot for a function an instance
    /// may be given under `member`, the highest of each line: what a base's
    /// read of the method as a value has to ask first.
    pub(in crate::build) fn own_slot_holders(&self, cls: &str, member: &str) -> Vec<String> {
        let holds = |k: &str| self.a.classes.get(k).is_some_and(|ci| ci.own_slot(member).is_some());
        self.a.class_order.iter()
            .filter(|k| *k != cls && crate::infer::Infer::derives_from(self.a, k, cls) && holds(k))
            .filter(|k| self.a.classes.get(*k).and_then(|ci| ci.base.clone()).is_none_or(|b| !holds(&b)))
            .cloned()
            .collect()
    }

    /// `o.m` as a value on a base whose subclasses may hold a function of
    /// their own under `m`: the instance's class decides, as node's lookup
    /// does.
    pub(in crate::build) fn own_or_method_below(
        &mut self, cls: &str, member: &str, o: Operand, want: &Ty, wr: Repr, span: Span, this: MethodThis,
    ) -> R<(RValue, Ty, Repr)> {
        let class = Ty::Class(cls.to_string());
        let Some(base) = o.local().or_else(|| self.into_temp(RValue::Use(o.clone()), class, Repr::F64).local()) else {
            return err(self.file, span, format!("`{member}` read off a value with no place to read it from"));
        };
        let out = self.temp(want.clone(), wr);
        let done = self.fresh();
        for holder in self.own_slot_holders(cls, member) {
            let is = self.into_temp(
                RValue::IsInstance { value: Operand::Copy(Place::Local(base)), base: cls.to_string(), class: holder.clone() },
                Ty::Bool, Repr::Int,
            );
            let (yes, no) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is, then: yes, else_: no });
            self.start(yes);
            let held = self.into_temp(RValue::Use(Operand::Copy(Place::Local(base))), Ty::Class(holder.clone()), Repr::F64);
            let (rv, t, r) = self.own_or_method(&holder, member, held, want, wr, span, this)?;
            let (rv, _, _) = self.convert(rv, t, r, want, wr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(done));
            self.start(no);
        }
        let (rv, t, r) = self.method_or_absent(cls, member, Operand::Copy(Place::Local(base)), this)?;
        let (rv, _, _) = self.convert(rv, t, r, want, wr);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(done));
        self.start(done);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), want.clone(), wr))
    }

    /// The entry a lookup of a method an instance may replace calls: the
    /// function the instance holds under the name where it holds one, and the
    /// class's body where it does not. The body itself is what a method read
    /// as a value and `super` reach, which is the prototype's and never asks.
    pub(in crate::build) fn own_entry(&mut self, cname: &str, member: &str, sig: &crate::infer::FnSig, span: Span) -> R<Body> {
        let Some(info) = self.a.classes.get(cname) else {
            return err(self.file, span, format!("unknown class `{cname}`"));
        };
        if sig.is_async || sig.is_generator {
            return err(self.file, span, format!(
                "`{member}` written over on an instance of `{cname}` is an `async` or generator method, \
                 whose entry asking the instance first is not built"));
        }
        let Some((slot, held)) = info.own_slot(member).map(|(i, f)| (i as u32, f.ty.clone())) else {
            return err(self.file, span, format!("`{cname}` keeps no slot for `{member}`"));
        };
        let raw = crate::infer::own_entry_symbol(cname, member).trim_start_matches('@').to_string();
        self.body = Body::new(raw, (sig.ret.clone(), sig.ret_repr));
        self.body.self_class = Some(cname.to_string());
        self.vars.clear();
        self.loops.clear();
        self.labels.clear();
        self.unwind.clear();
        self.unwind_entry.clear();
        let this = self.body.new_local(Ty::Class(cname.to_string()), Repr::F64, Some("this".into()));
        self.body.params.push(this);
        let mut taken = Vec::new();
        for (i, t) in sig.params.iter().enumerate() {
            let repr = sig.param_repr.get(i).copied().unwrap_or(Repr::F64);
            let l = self.body.new_local(t.clone(), repr, Some(format!("p{i}")));
            self.body.params.push(l);
            taken.push((l, t.clone(), repr));
        }
        let count = sig.takes_argc().then(|| {
            let l = self.body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
            self.body.params.push(l);
            self.body.argc = Some(l);
            l
        });
        let entry = self.fresh();
        self.reachable.clear();
        self.start_entry(entry);

        let own = self.into_temp(
            RValue::Load(Place::Field { base: this, index: slot, owner: FieldOwner::Class(cname.to_string()) }),
            held.clone(),
            Repr::F64,
        );
        let absent = self.into_temp(RValue::Binary(BinOp::Eq, own.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        let (proto, given) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: absent, then: proto, else_: given });

        self.start(given);
        let callee = self.into_temp(RValue::Use(own), held.inner().clone(), Repr::F64);
        let mut args = Vec::new();
        if matches!(held.inner(), Ty::Fn(f) if f.this_param.is_some()) {
            args.push(Operand::Copy(Place::Local(this)));
        }
        for (l, t, repr) in &taken {
            let (rv, ct, cr) = self.convert(RValue::Use(Operand::Copy(Place::Local(*l))), t.clone(), *repr, t, Repr::F64);
            args.push(self.materialise(rv, ct, cr));
        }
        let written = match count {
            Some(l) => Operand::Copy(Place::Local(l)),
            None => Operand::Const(Const::Int(taken.len() as i64)),
        };
        let rv = self.closure_call_n(Callee::Closure(callee), args, written, sig.ret.clone(), Repr::F64);
        self.own_entry_return(rv, &sig.ret, Repr::F64, sig.ret_repr);

        self.start(proto);
        let mut args = vec![Operand::Copy(Place::Local(this))];
        args.extend(taken.iter().map(|(l, _, _)| Operand::Copy(Place::Local(*l))));
        if let Some(l) = count {
            args.push(Operand::Copy(Place::Local(l)));
        }
        // The entry is this class's own, reached by a dispatch that already
        // settled the instance is exactly this class, so the prototype's is
        // this class's body.
        let rv = self.user_call(sig.ll_name.clone(), args, sig.ret.clone(), sig.ret_repr);
        self.own_entry_return(rv, &sig.ret, sig.ret_repr, sig.ret_repr);
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    fn own_entry_return(&mut self, rv: RValue, ret: &Ty, got: Repr, want: Repr) {
        if matches!(ret, Ty::Void | Ty::Never) {
            self.into_temp(rv, ret.clone(), got);
            self.terminate(Term::Return(None));
            return;
        }
        let (rv, t, r) = self.convert(rv, ret.clone(), got, ret, want);
        let v = self.into_temp(rv, t, r);
        self.terminate(Term::Return(Some(v)));
    }

    /// The body behind a method read as a value whose body reads `this`: the
    /// receiver the call names is handed to the method looked up on the
    /// object it was read off, and with none the `.detached` variant of
    /// that implementation runs, which throws where node's body would.
    fn detachable_thunk(&mut self, cls: &str, member: &str, sig: &crate::infer::FnSig, env_shape: u32) -> R<String> {
        let func = format!("ts.{cls}.{}.detachable", crate::infer::symbolic(member));
        if self.bound_thunks.insert(func.clone()) {
            if self.defer_witnesses {
                self.defer_helper(DeferredHelper::DetachableThunk {
                    name: func.clone(),
                    cls: cls.to_string(),
                    member: member.to_string(),
                    sig: Box::new(sig.clone()),
                    env_shape,
                });
                return Ok(func);
            }
            let built = self.build_detachable_body(&func, cls, member, sig, env_shape)?;
            self.extra.push(built);
        }
        Ok(func)
    }

    pub(in crate::build) fn build_detachable_body(
        &mut self,
        func: &str,
        cls: &str,
        member: &str,
        sig: &crate::infer::FnSig,
        env_shape: u32,
    ) -> R<Body> {
        let saved = self.swap_out();
        let built = self.detachable_body(func, cls, member, sig, env_shape);
        self.swap_in(saved);
        built
    }

    fn detachable_body(&mut self, func: &str, cls: &str, member: &str, sig: &crate::infer::FnSig, env_shape: u32) -> R<Body> {
        let class = Ty::Class(cls.to_string());
        let mut signature = sig.as_value();
        signature.this_param = Some(Arc::new(class.clone()));
        let (env, this, taken, count) =
            self.start_adapter_body_with(func, &signature, Ty::Undef, Some(env_shape), Some(class.clone()));
        let Some(this) = this else {
            return err(self.file, self.span, "a method read as a value takes its receiver first");
        };
        let looked_up = self.into_temp(
            RValue::Load(Place::Field { base: env, index: 0, owner: FieldOwner::Env(env_shape) }),
            class,
            Repr::F64,
        );
        let input = AdapterInput { sig: &signature, taken: &taken, count };
        // What the call answers, which for a coroutine is the promise or the
        // generator its spawner hands back rather than what its body returns.
        let (ret, repr) = if sig.is_async || sig.is_generator {
            (sig.call_result(), Repr::F64)
        } else {
            (sig.ret.clone(), sig.ret_repr)
        };
        let out = (ret != Ty::Void && ret != Ty::Never).then(|| self.temp(ret.clone(), repr));
        let receiver = Operand::Copy(Place::Local(this));
        let absent = self.into_temp(RValue::Binary(BinOp::Eq, receiver.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        let (none, some, join) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: absent, then: none, else_: some });

        self.start(some);
        let (rv, _, _) = self.adapter_method_call(&input, cls, member, looked_up.clone(), receiver, false);
        match out {
            Some(o) => self.emit(StmtKind::Assign(Place::Local(o), rv)),
            None => self.emit(StmtKind::Eval(rv)),
        }
        self.terminate(Term::Goto(join));

        // Which implementation the object it was read off has decides which
        // body throws, since what runs before the first read of `this` is
        // that body's own.
        self.start(none);
        let slot = crate::infer::VSlot::Method(member.to_string());
        let mut arms: Vec<(Const, BlockId, String)> = Vec::new();
        for candidate in self.a.class_order.clone() {
            if !self.a.instantiated.contains(&candidate) || !crate::infer::Infer::derives_from(self.a, &candidate, cls) {
                continue;
            }
            if let Some(ref live_classes) = self.live_classes_filter
                && !live_classes.contains(&candidate)
            {
                continue;
            }
            let Some(chosen) = self.a.slot_sig(&candidate, &slot) else { continue };
            let Some(id) = self.a.layout_id(&FieldOwner::Class(candidate.clone())) else { continue };
            self.want_detached(&chosen.ll_name);
            let target = format!("{}.detached", chosen.ll_name.trim_start_matches('@'));
            let block = arms.iter().find(|(_, _, t)| *t == target).map(|(_, b, _)| *b).unwrap_or_else(|| self.fresh());
            arms.push((Const::Int(i64::from(id)), block, target));
        }
        let Some((_, default, _)) = arms.first().cloned() else {
            let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(refuse));
            self.terminate(Term::Unreachable);
            self.start(join);
            let result = match out {
                Some(o) => RValue::Use(Operand::Copy(Place::Local(o))),
                None => RValue::Use(Operand::Const(Const::Undef)),
            };
            return Ok(self.finish_adapter_body(result, ret, repr, &signature.ret));
        };
        let which = self.into_temp(RValue::UnionIndex(looked_up), Ty::Num, Repr::Int);
        let switch = arms.iter().map(|(c, b, _)| (c.clone(), *b)).collect();
        self.terminate(Term::Switch { scrutinee: which, arms: switch, default });
        let mut done: Vec<BlockId> = Vec::new();
        for (_, block, target) in arms {
            if done.contains(&block) {
                continue;
            }
            done.push(block);
            self.start(block);
            let mut args = vec![Operand::Const(Const::Undef)];
            args.extend(self.adapter_arguments(&input, &sig.as_value(), &sig.param_repr));
            if sig.takes_argc() {
                args.push(Operand::Copy(Place::Local(count)));
            }
            let rv = self.call_with(Callee::Static(target), args, ret.clone(), repr);
            match out {
                Some(o) => self.emit(StmtKind::Assign(Place::Local(o), rv)),
                None => self.emit(StmtKind::Eval(rv)),
            }
            self.terminate(Term::Goto(join));
        }

        self.start(join);
        let result = match out {
            Some(o) => RValue::Use(Operand::Copy(Place::Local(o))),
            None => RValue::Use(Operand::Const(Const::Undef)),
        };
        Ok(self.finish_adapter_body(result, ret, repr, &signature.ret))
    }

    /// The entry that writes one data member of the value a witness
    /// carries, taking it as the member's type in the view.
    fn witness_setter(
        &mut self, symbol: &str, receiver: &Ty, member: &str, held: &Ty, want: &Ty,
    ) -> R<Body> {
        let target = crate::ty::FnTy::new(vec![want.clone()], Ty::Void);
        let (data, taken, _) = self.start_adapter_body(symbol, &target, receiver.clone(), None);
        let recv = Operand::Copy(Place::Local(data));
        let value = Operand::Copy(Place::Local(taken[0]));
        if !matches!(
            receiver.inner(),
            Ty::Shape(_)
                | Ty::Class(_)
                | Ty::Fn(_)
                | Ty::Iface(_)
                | Ty::Dict(_)
                | Ty::Unknown
                | Ty::Any
        ) {
            self.terminate(Term::Return(None));
            return Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))));
        }
        let (rv, _, _) = self.adapt_one(RValue::Use(value), want.clone(), held, Repr::F64);
        let v = self.materialise(rv, held.clone(), Repr::F64);
        self.member_store(recv, receiver, member, held, v)?;
        self.terminate(Term::Return(None));
        Ok(std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int))))
    }

    /// A member written into whichever layout a box holds, under the type
    /// that layout gives it, or among its properties past its fields.
    fn boxed_member_store(&mut self, recv: &Operand, member: &str, value: Operand) -> R<()> {
        let name = if let Some(name) = self.boxed_member_stores.get(member) {
            name.clone()
        } else {
            let name = format!("ts.boxed.store.{}", self.boxed_member_stores.len());
            self.boxed_member_stores.insert(member.to_string(), name.clone());
            if self.defer_witnesses {
                self.defer_helper(crate::build::DeferredHelper::BoxedMemberStore {
                    name: name.clone(),
                    member: member.to_string(),
                });
            } else {
                let body = self.build_boxed_member_store_body(&name, member)?;
                self.extra.push(body);
            }
            name
        };
        let call = self.user_call(name, vec![recv.clone(), value], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
        Ok(())
    }

    pub(in crate::build) fn build_boxed_member_store_body(&mut self, name: &str, member: &str) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Void, Repr::Int));
        self.body.small = true;
        let recv_local = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let value_local = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([recv_local, value_local]);
        let entry = self.fresh();
        self.start_entry(entry);
        let recv = Operand::Copy(Place::Local(recv_local));
        let value = Operand::Copy(Place::Local(value_local));
        let join = self.fresh();
        let built = (|| -> R<()> {
            self.desc_switch(
                &recv,
                Some(&Ty::Unknown),
                join,
                |me, holder| match holder {
                    Ty::Shape(_) => {
                        me.a.data_member(holder, member).is_some()
                            || me.rest_receiver(holder).is_some()
                    }
                    Ty::Class(c) if !me.a.unbuilt_classes.contains(c) => {
                        me.a.classes.get(c).is_some_and(|ci| {
                            ci.field(member).is_some() || ci.setters.contains_key(member)
                        }) || me.rest_receiver(holder).is_some()
                            || c == "Error"
                    }
                    _ => false,
                },
                |me, object, holder| {
                    let owner = match holder {
                        Ty::Shape(shape) => FieldOwner::Shape(*shape),
                        Ty::Class(class) => FieldOwner::Class(class.clone()),
                        _ => unreachable!(),
                    };
                    let direct_member = match holder {
                        Ty::Shape(_) => me.a.data_member(holder, member),
                        Ty::Class(c) => me.a.classes.get(c).and_then(|ci| {
                            if let Some((_, f)) = ci.field(member) {
                                Some(f.ty.clone())
                            } else if let Some(s) = ci.setters.get(member) {
                                s.params.first().cloned()
                            } else {
                                None
                            }
                        }),
                        _ => None,
                    };
                    match direct_member {
                        Some(held) => {
                            let (rv, ty, repr) = me.convert(
                                RValue::Use(value.clone()),
                                Ty::Unknown,
                                Repr::F64,
                                &held,
                                Repr::F64,
                            );
                            let v = me.materialise(rv, ty, repr);
                            me.member_store(object, holder, member, &held, v)?;
                        }
                        None if matches!(holder, Ty::Class(c) if c == "Error") => {
                            me.member_store(object, holder, member, &Ty::Unknown, value.clone())?;
                        }
                        None => {
                            let key = Operand::Const(Const::Str(me.intern(member)));
                            me.store_named(&object, &owner, key, value.clone(), me.span)?;
                        }
                    }
                    Ok(())
                },
            )?;
            let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(refuse));
            self.terminate(Term::Unreachable);
            self.start(join);
            self.terminate(Term::Return(None));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// Bind a static method that reads `this` to its class constructor value
    /// via a 1-capture closure, so structural/witness reads succeed without
    /// hitting `static_arm_get`'s detached-method refusal.
    pub(in crate::build) fn bound_static_method(
        &mut self,
        of: &super::statics::Statics,
        key: &str,
        member: &str,
        msig: &crate::infer::FnSig,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(this_ty) = msig.receiver.clone() else {
            return Ok(self.fn_as_value(key, msig));
        };
        let Some(this_op) = self.static_this(of, msig, self.span)? else {
            return Ok(self.fn_as_value(key, msig));
        };
        let func = format!("{}.static_bound", msig.ll_name.trim_start_matches('@'));
        let env_key = format!("\0static:{func}");
        let env_shape = *self.bound_envs.entry(env_key).or_insert_with(|| {
            let i = self.envs.len() as u32;
            self.envs.push(vec![crate::mir::EnvSlot {
                ll: this_ty.ll_held(Repr::F64),
                ty: this_ty.clone(),
                cell: false,
            }]);
            i
        });
        let mut signature = msig.as_value();
        signature.this_param = None;
        let kind = Self::fn_kind(msig.is_async, msig.is_generator);
        self.record_fn_meta(&func, member, msig.min_args as u32, kind, None);
        if self.bound_thunks.insert(func.clone()) {
            let saved = self.swap_out();
            let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
            let (env, taken, count) =
                self.start_adapter_body(&func, &signature, Ty::Undef, Some(env_shape));
            let bound_this = self.into_temp(
                RValue::Load(Place::Field {
                    base: env,
                    index: 0,
                    owner: FieldOwner::Env(env_shape),
                }),
                this_ty,
                Repr::F64,
            );
            let input = AdapterInput { sig: &signature, taken: &taken, count };
            let mut args = vec![bound_this];
            args.extend(self.adapter_arguments(&input, &signature, &msig.param_repr));
            if msig.takes_argc() {
                args.push(Operand::Copy(Place::Local(count)));
            }
            let (ret, repr) = if msig.is_async || msig.is_generator {
                (msig.call_result(), Repr::F64)
            } else {
                (msig.ret.clone(), msig.ret_repr)
            };
            let rv = self.call_with(Callee::Static(msig.ll_name.clone()), args, ret.clone(), repr);
            let built = self.finish_adapter_body(rv, ret, repr, &signature.ret);
            self.unwind_entry = saved_unwind_entry;
            self.swap_in(saved);
            self.extra.push(built);
        }
        let closure = RValue::Closure {
            func,
            env: vec![this_op],
            env_shape,
            kind: ClosureKind::Fresh,
            function_kind: crate::ty::FunctionKind::NonConstructor,
        };
        Ok((closure, Ty::Fn(Arc::new(signature)), Repr::F64))
    }

    /// One data member read off a value of a known layout: a field of a
    /// layout or a class, a class getter, or a callable's property.
    pub(in crate::build) fn member_value(&mut self, recv: Operand, receiver: &Ty, member: &str, held: &Ty) -> R<(RValue, Ty, Repr)> {
        if member == "length"
            && let Some(length) = self.own_length(recv.clone(), receiver.inner())
        {
            return Ok(self.convert(length, Ty::Num, Repr::Int, held, Repr::F64));
        }
        if let Some(property) = crate::api::property_on(receiver.inner(), member) {
            return self.builtin_property_value(recv, receiver.inner().clone(), property, held, Repr::F64, self.span);
        }
        // Views compose through the same getter row for every data type.
        if let Ty::Iface(s) = receiver.inner() {
            let shape = self.a.shapes[*s as usize].clone();
            let Some((slot, _)) = shape.field(member) else {
                let (rv, ty, repr) = self.view_property_get(recv, *s, member);
                return Ok(self.convert(rv, ty, repr, held, Repr::F64));
            };
            let slot = shape.witness_get_slot(slot);
            let rv = self.closure_call(
                Callee::Bound { witness: recv, view: *s, slot },
                Vec::new(),
                0,
                held.clone(),
                Repr::F64,
            );
            return Ok((rv, held.clone(), Repr::F64));
        }
        // A class's static, read off whichever class the value is. If the
        // class inherits from a dynamic factory base whose properties live on
        // the constructor closure rather than a class static global, fall
        // through to `function_property_read`.
        if let Ty::Fn(sig) = receiver.inner()
            && let Some(class) = crate::infer::class_constructed(sig)
            && self.a.static_member(&class, member).is_some()
        {
            let arms = self.a.static_arms(&class, member, false, false);
            if !arms.is_empty() {
                let of = super::statics::Statics::Value(recv.clone(), class);
                let needs_special = arms.iter().any(|arm| match &arm.target {
                    crate::infer::StaticTarget::Method(key) => {
                        self.a.fns.get(key).is_none_or(|msig| msig.receiver.is_some())
                    }
                    crate::infer::StaticTarget::Setter(_) => true,
                    _ => false,
                });
                if !needs_special {
                    if let Some((rv, ty, repr)) =
                        self.static_get(&of, member, Some((held.clone(), Repr::F64)), self.span)?
                    {
                        return Ok(self.convert(rv, ty, repr, held, Repr::F64));
                    }
                } else if arms.len() == 1 {
                    match &arms[0].target {
                        crate::infer::StaticTarget::Method(key) => {
                            if let Some(msig) = self.a.fns.get(key).cloned() {
                                let (rv, ty, repr) = self.bound_static_method(&of, key, member, &msig)?;
                                return Ok(self.convert(rv, ty, repr, held, Repr::F64));
                            }
                            // Generic static method with no monomorphic body: fall
                            // through to `function_property_read`.
                        }
                        crate::infer::StaticTarget::Setter(_) => {
                            if !held.nullish().is_some_and(|n| n.undef) && !matches!(held, Ty::Unknown | Ty::Any) {
                                let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                                self.emit(StmtKind::Eval(refuse));
                                self.terminate(Term::Unreachable);
                                let after = self.fresh();
                                self.start(after);
                                return Ok((RValue::Use(zero_of(held, Repr::F64)), held.clone(), Repr::F64));
                            }
                            return Ok(self.convert(
                                RValue::Use(Operand::Const(Const::Undef)),
                                Ty::Undef,
                                Repr::F64,
                                held,
                                Repr::F64,
                            ));
                        }
                        _ => {
                            let (rv, ty, repr) = self.static_arm_get(&of, &arms[0], self.span)?;
                            return Ok(self.convert(rv, ty, repr, held, Repr::F64));
                        }
                    }
                } else {
                    let out = self.temp(held.clone(), Repr::F64);
                    let keyed: Vec<(Vec<String>, crate::infer::StaticArm)> =
                        arms.into_iter().map(|arm| (arm.classes.clone(), arm)).collect();
                    let span = self.span;
                    self.class_arms(&recv, &keyed, |b, arm| {
                        let (rv, ty, repr) = match &arm.target {
                            crate::infer::StaticTarget::Method(key) => {
                                if let Some(msig) = b.a.fns.get(key).cloned() {
                                    if msig.receiver.is_some() {
                                        b.bound_static_method(&of, key, member, &msig)?
                                    } else {
                                        b.fn_as_value(key, &msig)
                                    }
                                } else {
                                    b.function_property_read_inner(
                                        recv.clone(),
                                        member,
                                        held,
                                        Repr::F64,
                                        true,
                                    )?
                                }
                            }
                            crate::infer::StaticTarget::Setter(_) => {
                                (RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64)
                            }
                            _ => b.static_arm_get(&of, arm, span)?,
                        };
                        let (rv, _, _) = b.convert(rv, ty, repr, held, Repr::F64);
                        b.emit(StmtKind::Assign(Place::Local(out), rv));
                        Ok(())
                    })?;
                    return Ok((RValue::Use(Operand::Copy(Place::Local(out))), held.clone(), Repr::F64));
                }
            }
        }
        if let Some((rv, t)) = self.function_meta(recv.clone(), receiver, member) {
            return Ok(self.convert(rv, t, Repr::F64, held, Repr::F64));
        }
        if matches!(receiver.inner(), Ty::Fn(_)) {
            if crate::api::function_property_needs_descriptor(member)
                && !self.is_declared_function_property(&recv, member)
            {
                let (rv, gt, gr) = self.function_property_read_inner(recv, member, &Ty::Unknown, Repr::F64, true)?;
                let got = self.materialise(rv, gt, gr);
                let absent = self.into_temp(
                    RValue::Binary(BinOp::Eq, got.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let (missing, present) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: absent, then: missing, else_: present });
                self.start(missing);
                let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(refuse));
                self.terminate(Term::Unreachable);
                self.start(present);
                return Ok(self.convert(RValue::Use(got), Ty::Unknown, Repr::F64, held, Repr::F64));
            }
            return self.function_property_read(recv, member, held, Repr::F64);
        }
        if *receiver.inner() == Ty::Unknown {
            if member.starts_with("@@") {
                let (rv, ty, r) = self.described_member_read(
                    &recv,
                    &Ty::Unknown,
                    member,
                    NodeId::DUMMY,
                    self.span,
                    super::member::DescribedMiss::Runtime,
                )?;
                return Ok(self.convert(rv, ty, r, held, Repr::F64));
            }
            let getter = self.property_getter(&Ty::Unknown)?;
            let key = Operand::Const(Const::Str(self.intern(member)));
            let call = RValue::Call { func: Callee::Static(getter), args: vec![recv, key, Operand::Const(Const::Int(1))] };
            return Ok(self.convert(call, Ty::Unknown, Repr::F64, held, Repr::F64));
        }
        // A property behind an accessor: the getter the layout holds, called
        // with the object as its receiver, or `undefined` where it has only
        // a setter.
        if let Ty::Shape(shape) = receiver.inner()
            && self.a.shapes[*shape as usize].field(member).is_none()
            && self.a.shapes[*shape as usize].accessed(member).is_some()
        {
            let Some(sig) = self.a.shapes[*shape as usize].accessor(true, member).map(|(_, sig)| sig.clone()) else {
                // Where the position cannot hold `undefined` the read stops,
                // as every read of a value its type does not name does.
                if !held.nullish().is_some_and(|n| n.undef) && !matches!(held, Ty::Unknown | Ty::Any) {
                    let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(refuse));
                    self.terminate(Term::Unreachable);
                    let after = self.fresh();
                    self.start(after);
                    return Ok((RValue::Use(zero_of(held, Repr::F64)), held.clone(), Repr::F64));
                }
                return Ok(self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, held, Repr::F64));
            };
            let getter = crate::infer::accessor_field(true, member);
            let Some((rv, ty, repr)) = self.named_field_value(&recv, receiver, &getter, self.span)? else {
                return err(self.file, self.span, format!("the getter behind `{member}` is not where its layout says"));
            };
            let callee = self.materialise(rv, ty, repr);
            let rv = self.closure_call(Callee::Closure(callee), vec![recv], 0, sig.ret.clone(), Repr::F64);
            return Ok(self.convert(rv, sig.ret, Repr::F64, held, Repr::F64));
        }
        if let Ty::Class(class) = receiver.inner()
            && let Some(g) = self.a.classes.get(class).and_then(|ci| ci.getters.get(member)).cloned()
            && self.a.classes.get(class).is_some_and(|ci| ci.field(member).is_none())
        {
            let slot = crate::infer::VSlot::Get(member.to_string());
            let callee = self.method_callee(class, &slot, recv.clone(), &g.ll_name);
            let rv = self.call_with(callee, vec![recv], g.ret.clone(), g.ret_repr);
            return Ok((rv, g.ret, g.ret_repr));
        }
        if matches!(receiver.inner(), Ty::Class(c) if c == "Error")
            && self.a.data_member(receiver, member).is_none()
        {
            let key = Operand::Const(Const::Str(self.intern(member)));
            let read = self.rt_call("ts_error_get_prop", vec![recv, key], Ty::Unknown, Repr::F64);
            return Ok(self.convert(read, Ty::Unknown, Repr::F64, held, Repr::F64));
        }
        match self.named_field_value(&recv, receiver, member, self.span)? {
            Some(read) => Ok(read),
            None => err(self.file, self.span, format!("a witness entry needs `{member}` on `{}`", self.a.show(receiver))),
        }
    }

    /// One data member written into a value of a known layout.
    pub(in crate::build) fn member_store(&mut self, recv: Operand, receiver: &Ty, member: &str, held: &Ty, value: Operand) -> R<()> {
        if *receiver.inner() == Ty::Unknown {
            let (rv, ty, repr) = self.convert(RValue::Use(value), held.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
            let value = self.materialise(rv, ty, repr);
            return self.boxed_member_store(&recv, member, value);
        }
        if let Ty::Fn(sig) = receiver.inner()
            && let Some(class) = crate::infer::class_constructed(sig)
            && self.a.static_target(&class, member, true).is_some()
        {
            let of = super::statics::Statics::Value(recv, class);
            return self.static_put(&of, member, value, (held.clone(), Repr::F64), self.span);
        }
        if matches!(receiver.inner(), Ty::Fn(_)) {
            if crate::api::function_property_write_needs_descriptor(member) {
                let refuse = self.rt_call("ts_unknown_opaque", vec![], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(refuse));
                self.terminate(Term::Unreachable);
                let dead = self.fresh();
                self.start(dead);
                return Ok(());
            }
            self.function_property_set(recv, member, RValue::Use(value), held.clone(), Repr::F64);
            return Ok(());
        }
        if let Ty::Iface(s) = receiver.inner() {
            let shape = self.a.shapes[*s as usize].clone();
            let Some((slot, _)) = shape.field(member) else {
                let (rv, ty, repr) = self.convert(RValue::Use(value), held.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                let value = self.materialise(rv, ty, repr);
                self.view_property_set(recv, *s, member, value);
                return Ok(());
            };
            let rv = self.closure_call(
                Callee::Bound { witness: recv, view: *s, slot: shape.witness_set_slot(slot) },
                vec![value],
                1,
                Ty::Void,
                Repr::Int,
            );
            self.emit(StmtKind::Eval(rv));
            return Ok(());
        }
        if matches!(receiver.inner(), Ty::Class(c) if c == "Error")
            && self.a.data_member(receiver, member).is_none()
        {
            let (rv, ty, repr) = self.convert(RValue::Use(value), held.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
            let val = self.materialise(rv, ty, repr);
            let key = Operand::Const(Const::Str(self.intern(member)));
            let call = self.rt_call("ts_error_set_prop", vec![recv, key, val], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(call));
            return Ok(());
        }
        // A property behind an accessor: the setter the layout holds, called
        // with the object as its receiver, and a `TypeError` where it has
        // only a getter.
        if let Ty::Shape(shape) = receiver.inner()
            && self.a.shapes[*shape as usize].field(member).is_none()
            && self.a.shapes[*shape as usize].accessed(member).is_some()
        {
            let Some(sig) = self.a.shapes[*shape as usize].accessor(false, member).map(|(_, sig)| sig.clone()) else {
                let name = self.intern(member);
                let refuse = self.rt_call("ts_getter_only", vec![Operand::Const(Const::Str(name))], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(refuse));
                self.terminate(Term::Unreachable);
                let after = self.fresh();
                self.start(after);
                return Ok(());
            };
            let setter = crate::infer::accessor_field(false, member);
            let Some((rv, ty, repr)) = self.named_field_value(&recv, receiver, &setter, self.span)? else {
                return err(self.file, self.span, format!("the setter behind `{member}` is not where its layout says"));
            };
            let callee = self.materialise(rv, ty, repr);
            let taken = sig.params.first().cloned().unwrap_or(Ty::Unknown);
            // The property may read `undefined` where its setter takes none,
            // so a value on its way in is looked at first.
            if held.is_opt() && !taken.is_opt() && !matches!(taken, Ty::Unknown | Ty::Any) {
                self.assert_present_reading(value.clone(), held, None)?;
            }
            let (value, ty, repr) = self.convert(RValue::Use(value), held.clone(), Repr::F64, &taken, Repr::F64);
            let value = self.materialise(value, ty, repr);
            let rv = self.closure_call(Callee::Closure(callee), vec![recv, value], 1, Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(rv));
            return Ok(());
        }
        let (index, owner, repr) = match receiver.inner() {
            Ty::Shape(shape) => {
                let Some((index, field)) = self.a.shapes[*shape as usize].field(member) else {
                    return Ok(());
                };
                (index as u32, FieldOwner::Shape(*shape), field.repr)
            }
            Ty::Class(class) => {
                if let Some(st) = self.a.classes.get(class).and_then(|ci| ci.setters.get(member)).cloned() {
                    let slot = crate::infer::VSlot::Set(member.to_string());
                    let callee = self.method_callee(class, &slot, recv.clone(), &st.ll_name);
                    let (rv, _, _) = self.convert(RValue::Use(value), held.clone(), Repr::F64, held, st.param_repr.first().copied().unwrap_or(Repr::F64));
                    let v = self.materialise(rv, held.clone(), st.param_repr.first().copied().unwrap_or(Repr::F64));
                    let rv = self.call_with(callee, vec![recv, v], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(rv));
                    return Ok(());
                }
                let Some((index, field)) = self.a.classes.get(class).and_then(|ci| ci.field(member)) else {
                    return Ok(());
                };
                (index as u32, FieldOwner::Class(class.clone()), field.repr)
            }
            Ty::TypedArray(_) => return Ok(()),
            _ => return err(self.file, self.span, format!("`{}` has no slot to write `{member}` into", self.a.show(receiver))),
        };
        let Some(base) = recv.local() else {
            return err(self.file, self.span, "a field write needs its receiver in a local");
        };
        let (rv, _, _) = self.convert(RValue::Use(value), held.clone(), Repr::F64, held, repr);
        self.emit(StmtKind::Assign(Place::Field { base, index, owner }, rv));
        Ok(())
    }

    /// Every table a value may be read through this view with, one per
    /// layout, class and view that has the members, for `ts.view.<shape>`
    /// to switch over. Asked once per view a method reads `this` through.
    /// Every view-to-view reading's tables, once every body that may ask for
    /// one is built: each layout or record a table of the first view is over
    /// gets its table for the second, and building those may ask for more,
    /// so this runs until it adds none. A record is read by name, so its
    /// table for the wider view finds whatever the object holds.
    /// Whether view `to` adds to view `from` and changes nothing it shares:
    /// every member both name is the same type in both. That is the reading
    /// `Recast` is for, `n as Wide` over a `Narrow`; one that changes a
    /// member's type, a context built at the widest arguments handed to a
    /// handler written for one command's, reads through the first view.
    pub(in crate::build) fn view_adds(&self, from: u32, to: u32) -> bool {
        let (f, t) = (&self.a.shapes[from as usize], &self.a.shapes[to as usize]);
        t.fields.iter().all(|m| {
            f.fields
                .iter()
                .find(|n| n.name == m.name)
                .is_none_or(|n| n.ty == m.ty || matches!(m.ty, Ty::Any | Ty::Unknown))
        })
    }

    /// Whether a concrete value behind view `from` satisfies view `to` directly,
    /// allowing `Recast` to unwrap the first `TsIface` into a single-level
    /// witness for `to` instead of stacking a nested `TsIface` on `fallback`.
    fn recast_receiver_fits(&self, from: u32, t: &Ty, to: u32) -> bool {
        let wanted = &self.a.shapes[to as usize];
        if wanted.index_value.is_some() {
            return false;
        }
        // A view some code reads as a layout of its own hands that code
        // the value at the layout's offsets, which only a value built for
        // the view has.
        if self
            .view_properties
            .get(&to)
            .is_some_and(|ps| ps.iter().any(|(_, a)| matches!(a, PropertyAccess::Layout(_))))
        {
            return false;
        }
        let adds = self.view_adds(from, to);
        let boxed = std::cell::RefCell::default();
        let assuming = std::cell::RefCell::default();
        let widened = std::cell::RefCell::default();
        let viewed = std::cell::RefCell::default();
        let relation = crate::relation::TypeRelation {
            a: self.a,
            boxed: &boxed,
            assuming: &assuming,
            widened: &widened,
            viewed: &viewed,
            no_views: true,
            type_level: false,
            js_erased: adds,
        };
        let has = |name: &str| -> Option<Ty> {
            match t {
                Ty::Shape(s) => self.a.shapes[*s as usize]
                    .fields
                    .iter()
                    .find(|f| f.name == name)
                    .map(|f| f.ty.clone()),
                Ty::Class(c) => self
                    .a
                    .classes
                    .get(c)
                    .and_then(|ci| ci.fields.iter().find(|f| f.name == name))
                    .map(|f| f.ty.clone()),
                _ => None,
            }
        };
        match t {
            Ty::Shape(_) => {
                wanted.fields.iter().all(|m| match has(&m.name) {
                    Some(ty) => ty == m.ty || relation.compatible(&ty, &m.ty),
                    None => m.optional,
                }) || relation.satisfies_view(t, to)
            }
            Ty::Class(c) => {
                if self.a.unbuilt_classes.contains(c) {
                    return false;
                }
                if wanted.fields.iter().all(|m| match has(&m.name) {
                    Some(ty) => ty == m.ty || relation.compatible(&ty, &m.ty),
                    None => m.optional,
                }) || relation.satisfies_view(t, to)
                {
                    return true;
                }
                self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                    && wanted.fields.iter().all(|m| {
                        if let Some(held) = self.a.data_member(t, &m.name) {
                            held == m.ty || relation.compatible(&held, &m.ty)
                        } else if let Some(sig) = self.a.bound_method(t, &m.name) {
                            let mt = Ty::Fn(Arc::new(sig));
                            mt == m.ty || relation.compatible(&mt, m.ty.inner())
                        } else {
                            self.can_narrow_from_unknown(&m.ty)
                        }
                    })
            }
            Ty::Dict(v) => {
                if **v == Ty::Unknown {
                    adds || wanted.fields.iter().all(|m| self.can_narrow_from_unknown(&m.ty))
                } else {
                    wanted.fields.iter().all(|m| {
                        m.optional || m.name.starts_with("@@") || relation.compatible(v, &m.ty)
                    })
                }
            }
            Ty::Unknown => wanted.fields.iter().all(|m| self.can_narrow_from_unknown(&m.ty)),
            _ => false,
        }
    }

    pub(in crate::build) fn settle_recasts(&mut self) {
        for &(from, to) in self.recast_pairs.keys() {
            self.view_flows.insert((from, to));
        }
        loop {
            let before = self.witnesses.len();
            for (from, to) in self.view_flows.iter().copied().collect::<Vec<_>>() {
                for symbol in self.tables_of_view(from) {
                    let receiver = self.witnesses[&symbol].receiver.clone();
                    if matches!(receiver.inner(), Ty::Iface(_)) {
                        continue;
                    }
                    let target = if receiver == Ty::Undef {
                        crate::mir::absent_witness(to)
                    } else {
                        format!("vt.{}.{}", to, crate::ty::sanitise_ty(&format!("{}", receiver.inner())))
                    };
                    if receiver == Ty::Undef || self.recast_receiver_fits(from, &receiver, to) {
                        self.ensure_witness_table(&target, &receiver, to);
                    } else {
                        self.ensure_witness_table_forgiving(&target, &receiver, to);
                    }
                }
            }
            if self.witnesses.len() == before {
                break;
            }
        }
        for (from, to) in self.view_flows.iter().copied().collect::<Vec<_>>() {
            let mut arms = Vec::new();
            for symbol in self.tables_of_view(from) {
                let receiver = self.witnesses[&symbol].receiver.clone();
                if matches!(receiver.inner(), Ty::Iface(_)) {
                    continue;
                }
                let target = if receiver == Ty::Undef {
                    crate::mir::absent_witness(to)
                } else {
                    format!("vt.{}.{}", to, crate::ty::sanitise_ty(&format!("{}", receiver.inner())))
                };
                arms.push((symbol, target));
            }
            let fallback = if self.always_active_flows.contains(&(from, to)) {
                "*".to_string()
            } else {
                String::new()
            };
            self.recasts.insert((from, to), (arms, fallback));
        }
    }

    pub(in crate::build) fn ensure_views(&mut self, view: u32) {
        if self.defer_witnesses {
            self.wanted_views.insert(view);
            self.views.entry(view).or_default();
            return;
        }
        if self.views.contains_key(&view) {
            return;
        }
        self.views.insert(view, Vec::new());
        let boxed = std::cell::RefCell::default();
        let assuming = std::cell::RefCell::default();
        let widened = std::cell::RefCell::default();
        let viewed = std::cell::RefCell::default();
        let relation = crate::relation::TypeRelation { a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed, no_views: true, type_level: false, js_erased: true };
        let mut candidates: Vec<(bool, u32, Ty)> = Vec::new();
        for i in 0..self.a.shapes.len() as u32 {
            let sh = &self.a.shapes[i as usize];
            if sh.fields.is_empty() {
                continue;
            }
            // The view's own layout is what a witness of it carries, and
            // what a table entry hands a method as its receiver.
            if i == view {
                candidates.push((false, i, Ty::Shape(i)));
                continue;
            }
            let is_view = self.a.viewed.contains(&i) || self.a.is_method_shape(i);
            if is_view {
                if relation.satisfies_view(&Ty::Iface(i), view) {
                    self.view_flows.insert((i, view));
                    self.always_active_flows.insert((i, view));
                }
                if !self.a.is_method_shape(i) && relation.satisfies_view(&Ty::Shape(i), view) {
                    candidates.push((false, i, Ty::Shape(i)));
                }
            } else if relation.satisfies_view(&Ty::Shape(i), view) {
                candidates.push((false, i, Ty::Shape(i)));
            }
        }
        let unbuilt = self.a.unbuilt_classes.clone();
        for name in self.a.class_order.clone() {
            // A prototype object's slots are a class no value is ever an
            // instance of, and a class only a type names has no instance.
            if self.a.proto_objects.values().any(|p| *p == name) || unbuilt.contains(&name) {
                continue;
            }
            let ty = Ty::Class(name.clone());
            if let Some(id) = self.a.layout_id(&FieldOwner::Class(name.clone()))
                && relation.satisfies_view(&ty, view)
            {
                candidates.push((false, id, ty));
            }
        }
        let mut arms = Vec::new();
        let mut seen_tables: HashSet<String> = HashSet::default();
        for (is_view, id, ty) in candidates {
            let symbol = format!("vt.{}.{}", view, crate::ty::sanitise_ty(&format!("{}", ty.inner())));
            self.ensure_witness_table(&symbol, &ty, view);
            if seen_tables.insert(symbol.clone()) {
                arms.push(crate::mir::ViewArm { is_view, id, table: symbol });
            }
        }
        // Any concrete shape/class that already has a witness table for `view`
        // (e.g. built via recast or direct witness conversion) must also be
        // accepted by `ts.view.<view>` so it agrees with `ts.bound.lookup`.
        for symbol in self.tables_of_view(view) {
            if !seen_tables.insert(symbol.clone()) {
                continue;
            }
            let receiver = self.witnesses[&symbol].receiver.clone();
            let id = match receiver.inner() {
                Ty::Shape(s) => self.a.layout_id(&FieldOwner::Shape(*s)),
                Ty::Class(c) => self.a.layout_id(&FieldOwner::Class(c.clone())),
                _ => None,
            };
            if let Some(id) = id {
                arms.push(crate::mir::ViewArm { is_view: false, id, table: symbol });
            }
        }
        self.ensure_witness_table(&crate::mir::absent_witness(view), &Ty::Undef, view);
        if self.a.shapes.get(view as usize).is_some_and(|s| s.index_value.is_none()) {
            self.ensure_witness_table(
                &crate::mir::record_witness(view),
                &Ty::Dict(Arc::new(Ty::Unknown)),
                view,
            );
        }
        self.views.insert(view, arms);
    }

    /// Incrementally materialize `ViewArm`s for a live `view` using only newly
    /// live shapes, interfaces, and classes since the last round. Returns `true`
    /// if any new arm or witness table was added.
    #[expect(clippy::too_many_arguments)]
    pub(in crate::build) fn materialize_view_arms(
        &mut self,
        view: u32,
        first_time: bool,
        new_shapes: &[u32],
        new_ifaces: &[u32],
        new_classes: &[String],
        check_tables: bool,
        live_shapes: &HashSet<u32>,
        live_classes: &HashSet<String>,
        live_ifaces: &HashSet<u32>,
        proto_object_names: &HashSet<String>,
        newly_live_tables: &mut Vec<String>,
    ) -> bool {
        let mut changed = false;
        if first_time {
            let absent = crate::mir::absent_witness(view);
            if !self.witnesses.contains_key(&absent) {
                self.ensure_witness_table(&absent, &Ty::Undef, view);
                newly_live_tables.push(absent.trim_start_matches('@').to_string());
                changed = true;
            }
            if self.a.shapes.get(view as usize).is_some_and(|s| s.index_value.is_none()) {
                let rec = crate::mir::record_witness(view);
                if !self.witnesses.contains_key(&rec) {
                    self.ensure_witness_table(&rec, &Ty::Dict(Arc::new(Ty::Unknown)), view);
                    newly_live_tables.push(rec.trim_start_matches('@').to_string());
                    changed = true;
                }
            }
        }
        let existing: HashSet<String> = self
            .views
            .get(&view)
            .map(|arms| arms.iter().map(|a| a.table.clone()).collect())
            .unwrap_or_default();

        let mut candidates: Vec<(bool, u32, Ty)> = Vec::new();
        let mut iface_flows: Vec<u32> = Vec::new();
        if !new_shapes.is_empty() || !new_ifaces.is_empty() || !new_classes.is_empty() {
            let boxed = std::cell::RefCell::default();
            let assuming = std::cell::RefCell::default();
            let widened = std::cell::RefCell::default();
            let viewed = std::cell::RefCell::default();
            let relation = crate::relation::TypeRelation {
                a: self.a,
                boxed: &boxed,
                assuming: &assuming,
                widened: &widened,
                viewed: &viewed,
                no_views: true,
                type_level: false,
                js_erased: true,
            };
            let mut shape_ids: Vec<u32> = new_shapes
                .iter()
                .chain(new_ifaces.iter())
                .copied()
                .collect();
            shape_ids.sort_unstable();
            shape_ids.dedup();
            for i in shape_ids {
                let Some(sh) = self.a.shapes.get(i as usize) else { continue };
                if sh.fields.is_empty() {
                    continue;
                }
                if i == view {
                    if live_shapes.contains(&i) {
                        candidates.push((false, i, Ty::Shape(i)));
                    }
                    continue;
                }
                let is_view = self.a.viewed.contains(&i) || self.a.is_method_shape(i);
                if is_view {
                    if live_ifaces.contains(&i) && relation.satisfies_view(&Ty::Iface(i), view) {
                        iface_flows.push(i);
                    }
                    if live_shapes.contains(&i)
                        && !self.a.is_method_shape(i)
                        && relation.satisfies_view(&Ty::Shape(i), view)
                    {
                        candidates.push((false, i, Ty::Shape(i)));
                    }
                } else if live_shapes.contains(&i) && relation.satisfies_view(&Ty::Shape(i), view) {
                    candidates.push((false, i, Ty::Shape(i)));
                }
            }
            for name in new_classes {
                if self.a.unbuilt_classes.contains(name)
                    || proto_object_names.contains(name)
                    || !self.a.classes.contains_key(name)
                {
                    continue;
                }
                let ty = Ty::Class(name.clone());
                if let Some(id) = self.a.layout_id(&FieldOwner::Class(name.clone()))
                    && relation.satisfies_view(&ty, view)
                {
                    candidates.push((false, id, ty));
                }
            }
        }
        for from in iface_flows {
            if self.view_flows.insert((from, view)) {
                changed = true;
            }
            if self.always_active_flows.insert((from, view)) {
                changed = true;
            }
        }
        let mut new_arms = Vec::new();
        let mut seen_new: HashSet<String> = existing;
        for (is_view, id, ty) in candidates {
            let symbol = format!("vt.{}.{}", view, crate::ty::sanitise_ty(&format!("{}", ty.inner())));
            let mut added_live = false;
            if !self.witnesses.contains_key(&symbol) {
                self.ensure_witness_table(&symbol, &ty, view);
                added_live = true;
                changed = true;
            }
            if seen_new.insert(symbol.clone()) {
                added_live = true;
                new_arms.push(crate::mir::ViewArm { is_view, id, table: symbol.clone() });
                changed = true;
            }
            if added_live {
                newly_live_tables.push(symbol.trim_start_matches('@').to_string());
            }
        }
        // Any live concrete shape/class that already has a witness table for
        // `view` (e.g. created by direct witness conversion or `settle_recasts`)
        // must also be present in `ts.view.<view>` so `ts.view.<view>` matches
        // every layout that `ts.bound.lookup.<view>.*` dispatches.
        if check_tables {
            for symbol in self.tables_of_view(view) {
                if !seen_new.insert(symbol.clone()) {
                    continue;
                }
                let receiver = self.witnesses[&symbol].receiver.clone();
                let id = match receiver.inner() {
                    Ty::Shape(s) if live_shapes.contains(s) => self.a.layout_id(&FieldOwner::Shape(*s)),
                    Ty::Class(c) if live_classes.contains(c) => {
                        self.a.layout_id(&FieldOwner::Class(c.clone()))
                    }
                    _ => None,
                };
                if let Some(id) = id {
                    new_arms.push(crate::mir::ViewArm { is_view: false, id, table: symbol.clone() });
                    newly_live_tables.push(symbol.trim_start_matches('@').to_string());
                    changed = true;
                }
            }
        }
        if !new_arms.is_empty() {
            let entry = self.views.entry(view).or_default();
            entry.extend(new_arms);
            entry.sort_by(|a, b| (a.is_view, a.id, &a.table).cmp(&(b.is_view, b.id, &b.table)));
        }
        changed
    }

    /// Incrementally materialize target witness tables for a live `(from, to)`
    /// `view_flows` edge across every live concrete receiver in `from`
    /// (excluding nested `Ty::Iface(_)` receivers, including `Ty::Undef`).
    pub(in crate::build) fn materialize_view_flow_arms(
        &mut self,
        from: u32,
        to: u32,
        always_active: bool,
        live_bodies: &HashSet<String>,
        processed_from: &mut HashSet<String>,
        newly_live_tables: &mut Vec<String>,
    ) -> bool {
        let pending_syms: Vec<String> = match self.view_tables.get(&from) {
            Some(ts) => ts
                .iter()
                .filter(|s| {
                    !processed_from.contains(s.as_str())
                        && live_bodies.contains(s.trim_start_matches('@'))
                })
                .cloned()
                .collect(),
            None => Vec::new(),
        };
        let fallback = if always_active { "*".to_string() } else { String::new() };
        if pending_syms.is_empty() {
            let entry = self
                .recasts
                .entry((from, to))
                .or_insert_with(|| (Vec::new(), fallback.clone()));
            if always_active && entry.1.is_empty() {
                entry.1 = fallback;
            }
            return false;
        }
        let mut changed = false;
        let existing: HashSet<(String, String)> = self
            .recasts
            .get(&(from, to))
            .map(|(arms, _)| arms.iter().cloned().collect())
            .unwrap_or_default();
        let mut new_arms = Vec::new();
        for symbol in pending_syms {
            processed_from.insert(symbol.clone());
            let receiver = self.witnesses[&symbol].receiver.clone();
            if matches!(receiver.inner(), Ty::Iface(_)) {
                continue;
            }
            let target = if receiver == Ty::Undef {
                crate::mir::absent_witness(to)
            } else {
                format!("vt.{}.{}", to, crate::ty::sanitise_ty(&format!("{}", receiver.inner())))
            };
            let mut added_live = false;
            if !self.witnesses.contains_key(&target) {
                if receiver == Ty::Undef || self.recast_receiver_fits(from, &receiver, to) {
                    self.ensure_witness_table(&target, &receiver, to);
                } else {
                    self.ensure_witness_table_forgiving(&target, &receiver, to);
                }
                added_live = true;
                changed = true;
            }
            let pair = (symbol, target.clone());
            if !existing.contains(&pair) {
                added_live = true;
                new_arms.push(pair);
                changed = true;
            }
            if added_live {
                newly_live_tables.push(target.trim_start_matches('@').to_string());
            }
        }
        let entry = self
            .recasts
            .entry((from, to))
            .or_insert_with(|| (Vec::new(), fallback.clone()));
        if always_active && entry.1.is_empty() {
            entry.1 = fallback;
        }
        if !new_arms.is_empty() {
            entry.0.extend(new_arms);
            entry.0.sort();
            entry.0.dedup();
        }
        changed
    }

    /// Materialize only the witness value / entry / property adapter bodies
    /// actually demanded by `live` witness tables and `live.bound_slots`.
    pub(in crate::build) fn materialize_witness_slots(
        &mut self,
        live: &crate::mir::Reached,
        attempted_values: &mut HashSet<String>,
        attempted_entries: &mut HashSet<(String, u32)>,
        attempted_props: &mut HashSet<(String, usize)>,
    ) -> bool {
        let mut changed = false;
        let live_syms: Vec<String> = self
            .witnesses
            .keys()
            .filter(|sym| live.bodies.contains(sym.trim_start_matches('@')))
            .cloned()
            .collect();
        let mut slots_by_view: HashMap<u32, Vec<u32>> = HashMap::default();
        let mut wildcard_slots: Vec<u32> = Vec::new();
        for &(opt_v, slot) in &live.bound_slots {
            if slot == crate::mir::WitnessTable::ALWAYS_NULL_SLOT {
                continue;
            }
            match opt_v {
                Some(v) => slots_by_view.entry(v).or_default().push(slot),
                None => wildcard_slots.push(slot),
            }
        }
        for v in slots_by_view.values_mut() {
            v.sort_unstable();
            v.dedup();
        }
        wildcard_slots.sort_unstable();
        wildcard_slots.dedup();

        for sym in live_syms {
            let Some(view) = self.witnesses.get(&sym).and_then(|t| t.view) else { continue };
            if (live.erased_views_wildcard
                || live.erased_views.contains(&view)
                || self.erased_views.contains(&view))
                && self.witnesses[&sym].value.is_none()
                && attempted_values.insert(sym.clone())
            {
                self.ensure_witness_value(&sym);
                if self.witnesses[&sym].value.is_some() {
                    changed = true;
                }
            }
            let declared = 3 * self.a.shapes[view as usize].fields.len() as u32;
            let view_slots = slots_by_view.get(&view).map(Vec::as_slice).unwrap_or(&[]);
            for &slot in view_slots.iter().chain(wildcard_slots.iter()) {
                if slot < declared {
                    if self.view_entries.get(&view).is_some_and(|e| e.contains(&slot))
                        && self.witnesses[&sym].entries.get(slot as usize).is_none_or(Option::is_none)
                        && attempted_entries.insert((sym.clone(), slot))
                    {
                        self.ensure_witness_entry(&sym, view, slot);
                        if self.witnesses[&sym].entries.get(slot as usize).is_some_and(Option::is_some) {
                            changed = true;
                        }
                    }
                } else {
                    let idx = (slot - declared) as usize;
                    if self.view_properties.get(&view).is_some_and(|p| idx < p.len())
                        && self.witnesses[&sym].properties.get(idx).is_none_or(Option::is_none)
                        && attempted_props.insert((sym.clone(), idx))
                    {
                        self.ensure_view_property(&sym, view, idx);
                        if self.witnesses[&sym].properties.get(idx).is_some_and(Option::is_some) {
                            changed = true;
                        }
                    }
                }
            }
        }
        changed
    }

    /// Bound closures and interface entries share class dispatch and ABI
    /// adaptation. Lookup and `this` are distinct for `a.method.bind(b)`.
    ///
    /// `lookup` says whether the object is asked for the member here, as an
    /// interface entry does, or was asked already, as a method read as a
    /// value was: that one is the prototype's, whatever the instance holds
    /// under the name by the time it is called.
    pub(in crate::build) fn adapter_method_call(
        &mut self, input: &AdapterInput<'_>, class: &str, member: &str,
        looked_up: Operand, recv: Operand, lookup: bool,
    ) -> (RValue, Ty, Repr) {
        let sig = self.a.classes[class].methods[member].clone();
        let mut args = vec![recv];
        args.extend(self.adapter_arguments(input, &sig.as_value(), &sig.param_repr));
        if sig.takes_argc() {
            args.push(Operand::Copy(Place::Local(input.count)));
        }
        let method = crate::infer::VSlot::Method(member.to_string());
        let callee = if lookup || self.a.classes[class].own_slot(member).is_none() {
            self.method_callee(class, &method, looked_up, &sig.ll_name)
        } else {
            Callee::Static(sig.ll_name.clone())
        };
        let (ret, repr) = if sig.is_async || sig.is_generator {
            (sig.call_result(), Repr::F64)
        } else {
            (sig.ret.clone(), sig.ret_repr)
        };
        (self.call_with(callee, args, ret.clone(), repr), ret, repr)
    }

    fn call_with_method_this(
        &mut self,
        callee: Operand,
        args: Vec<Operand>,
        argc: Operand,
        recv: Operand,
        receiver: &Ty,
        ret: &Ty,
    ) -> (RValue, Ty, Repr) {
        let can_box = self.can_widen_to_unknown(receiver)
            || (crate::ty::describable(receiver.inner())
                && self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some());
        if !can_box {
            return (
                self.closure_call_n(Callee::Closure(callee), args, argc, ret.clone(), Repr::F64),
                ret.clone(),
                Repr::F64,
            );
        }
        let (boxed_rv, _, _) =
            self.convert(RValue::Use(recv), receiver.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
        let boxed_recv = self.materialise(boxed_rv, Ty::Unknown, Repr::F64);
        let set_call = self.rt_call(
            "ts_method_this_set",
            vec![callee.clone(), boxed_recv],
            Ty::Void,
            Repr::Int,
        );
        self.emit(StmtKind::Eval(set_call));
        let call_rv = self.closure_call_n(Callee::Closure(callee), args, argc, ret.clone(), Repr::F64);
        let out_rv = if *ret == Ty::Void || *ret == Ty::Never {
            self.emit(StmtKind::Eval(call_rv));
            RValue::Use(Operand::Const(Const::Undef))
        } else {
            let res = self.into_temp(call_rv, ret.clone(), Repr::F64);
            RValue::Use(res)
        };
        let clear_call = self.rt_call("ts_method_this_clear", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(clear_call));
        (out_rv, ret.clone(), Repr::F64)
    }

    fn witness_unknown_fn_caller(&mut self, n_pos: usize) -> R<String> {
        let js_nullable = self.is_js_nullable_narrow();
        let name = format!("ts.unknown.fn_call.{n_pos}.{}", u8::from(js_nullable));
        if !self.lifted.insert(name.clone()) {
            return Ok(name);
        }
        if self.defer_witnesses {
            self.defer_helper(DeferredHelper::UnknownFnCall { name: name.clone(), n_pos });
            return Ok(name);
        }
        match self.build_unknown_fn_caller_body(&name, n_pos) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.lifted.remove(&name);
                Err(e)
            }
        }
    }

    fn witness_any_key_caller(&mut self, prop: &str, n_pos: usize) -> R<String> {
        let js_nullable = self.is_js_nullable_narrow();
        let cache_key = (prop.to_string(), n_pos, js_nullable);
        if let Some(name) = self.any_key_callers.get(&cache_key) {
            return Ok(name.clone());
        }
        let name = format!(
            "ts.any.call_key.{}.{n_pos}.{}",
            self.any_key_callers.len(),
            u8::from(js_nullable)
        );
        self.any_key_callers.insert(cache_key.clone(), name.clone());
        if self.defer_witnesses {
            self.defer_helper(DeferredHelper::AnyKeyCaller {
                name: name.clone(),
                prop: prop.to_string(),
                n_pos,
            });
            return Ok(name);
        }
        match self.build_any_key_caller_body(&name, prop, n_pos) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.any_key_callers.remove(&cache_key);
                Err(e)
            }
        }
    }

    fn witness_is_array_index(name: &str) -> bool {
        let b = name.as_bytes();
        if b.is_empty() || b.len() > 10 || (b.len() > 1 && b[0] == b'0') {
            return false;
        }
        if !b.iter().all(u8::is_ascii_digit) {
            return false;
        }
        name.parse::<u64>().is_ok_and(|n| n < u64::from(u32::MAX))
    }

    fn witness_entry(
        &mut self, symbol: &str, receiver: &Ty, member: &str, held: Option<&Ty>,
        bound_source: Option<&crate::ty::FnTy>, target: &crate::ty::FnTy,
    ) -> R<Body> {
        let source = bound_source.unwrap_or(target);
        let (data, taken, count) = self.start_adapter_body(symbol, target, receiver.clone(), None);
        let input = AdapterInput { sig: target, taken: &taken, count };
        let recv = Operand::Copy(Place::Local(data));
        let bound = match receiver {
            Ty::Class(class) => self.a.bound_methods.get(&(class.clone(), member.to_string())).cloned(),
            _ => None,
        };
        let member = bound.as_deref().unwrap_or(member);
        let (rv, ret, repr) = if let Ty::Class(class) = receiver
            && self.a.classes.get(class).is_some_and(|ci| ci.methods.contains_key(member))
        {
            self.adapter_method_call(&input, class, member, recv.clone(), recv, true)
        } else if let Ty::Fn(sig) = receiver
            && let Some(class) = crate::infer::class_constructed(sig)
            && matches!(self.a.static_member(&class, member), Some(crate::infer::StaticMember::Method(_)))
        {
            self.adapter_static_call(&input, &class, member, recv)?
        } else if let Ty::Class(class) = receiver
            && self.a.classes.get(class).is_some_and(|ci| ci.field(member).is_none())
            && let Some((owner, f)) = self.a.proto_slot(class, member)
        {
            // A closure in a prototype slot, called with the instance as
            // its receiver where it takes one, or stashed in the runtime
            // method-`this` slot when the closure's static signature drops `this`.
            let g = Analysis::proto_global(&owner, member);
            let callee = self.into_temp(RValue::Load(Place::Global(g)), f.ty, Repr::F64);
            let mut args = self.adapter_arguments(&input, source, &[]);
            if source.this_param.is_some() {
                args.insert(0, Operand::Const(Const::Undef));
                self.with_receiver(&mut args, source, recv, receiver);
                (self.closure_call_n(Callee::Closure(callee), args,
                    Operand::Copy(Place::Local(count)), source.ret.clone(), Repr::F64),
                    source.ret.clone(), Repr::F64)
            } else {
                self.call_with_method_this(
                    callee,
                    args,
                    Operand::Copy(Place::Local(count)),
                    recv,
                    receiver,
                    &source.ret,
                )
            }
        } else if let Ty::Iface(s) = receiver
            && held.is_some_and(|ty| matches!(ty.inner(), Ty::Fn(_)))
        {
            // A method of a view over a view goes through the inner table's
            // entry, which is bound to the value already.
            let Some((slot, _)) = self.a.shapes[*s as usize].field(member) else {
                return err(self.file, self.span, format!("a witness entry needs `{member}` on `{}`", self.a.show(receiver)));
            };
            let args = self.adapter_arguments(&input, source, &[]);
            (self.closure_call_n(Callee::Bound { witness: recv, view: *s, slot: slot as u32 }, args,
                Operand::Copy(Place::Local(count)), source.ret.clone(), Repr::F64),
                source.ret.clone(), Repr::F64)
        } else if bound_source.is_none()
            && (matches!(receiver.inner(), Ty::Dict(_) | Ty::Unknown)
                || (self.a.data_member(receiver, member).is_none()
                    && matches!(
                        receiver.inner(),
                        Ty::Class(c) if self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                    ))
                || held.is_some_and(|h| matches!(h.inner(), Ty::Unknown | Ty::Any)))
        {
            // Dynamically looked-up method on a `TsMap` (walking `TsMap.proto`),
            // an `instance_proto` class, `unknown`, or a dynamically-typed
            // (`unknown`/`any`) member: fuse property lookup + invocation into
            // `ts.any.call_key.*` (`@ts.ckic` inline-cached) whenever sound,
            // falling back to `member_value` + `unknown_fn_caller` otherwise.
            let fast_unknown_call = !target.rest
                && !target.construct
                && !target.abstract_construct
                && target.params.len() <= 4
                && target
                    .params
                    .iter()
                    .all(|p| *p != Ty::Never && self.can_widen_to_unknown(p))
                && self.can_narrow_from_unknown(&target.ret);
            let fuse_any_key = fast_unknown_call
                && !member.starts_with("@@")
                && !member.starts_with('#')
                && !member.starts_with('\0')
                && !Self::witness_is_array_index(member)
                && self.can_widen_to_unknown(receiver)
                && crate::api::property_on(receiver.inner(), member).is_none()
                && (matches!(receiver.inner(), Ty::Unknown | Ty::Any | Ty::Dict(_))
                    || matches!(
                        receiver.inner(),
                        Ty::Class(c)
                            if !self.a.unbuilt_classes.contains(c)
                                && self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                                && self.known_desc_id(receiver.inner()).is_some()
                    ));
            if fuse_any_key {
                let (trv, _, _) =
                    self.convert(RValue::Use(recv), receiver.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                let recv_unk = self.materialise(trv, Ty::Unknown, Repr::F64);
                let msg = Operand::Const(Const::Str(
                    self.intern(&format!("{member} is not a function")),
                ));
                let max_pos = target.params.len();
                let req = target.required_count().min(max_pos);
                let mut prefix_args = Vec::with_capacity(2 + max_pos);
                prefix_args.push(recv_unk);
                for (&local, param_ty) in taken.iter().zip(&target.params).take(req) {
                    let (arv, at, ar) = self.convert(
                        RValue::Use(Operand::Copy(Place::Local(local))),
                        param_ty.clone(),
                        Repr::F64,
                        &Ty::Unknown,
                        Repr::F64,
                    );
                    prefix_args.push(self.materialise(arv, at, ar));
                }
                if req == max_pos {
                    prefix_args.push(msg);
                    let helper = self.witness_any_key_caller(member, max_pos)?;
                    (self.user_call(helper, prefix_args, Ty::Unknown, Repr::F64), Ty::Unknown, Repr::F64)
                } else {
                    let out = self.temp(Ty::Unknown, Repr::F64);
                    let join = self.fresh();
                    let default_bb = self.fresh();
                    let mut arms = Vec::with_capacity(max_pos - req);
                    let mut arm_bbs = Vec::with_capacity(max_pos - req);
                    for n in req..max_pos {
                        let bb = self.fresh();
                        arms.push((Const::Int(n as i64), bb));
                        arm_bbs.push((n, bb));
                    }
                    self.terminate(Term::Switch {
                        scrutinee: Operand::Copy(Place::Local(count)),
                        arms,
                        default: default_bb,
                    });
                    for (n, bb) in arm_bbs {
                        self.start(bb);
                        let mut call_args = prefix_args.clone();
                        for (&local, param_ty) in taken[req..n].iter().zip(&target.params[req..n]) {
                            let (arv, at, ar) = self.convert(
                                RValue::Use(Operand::Copy(Place::Local(local))),
                                param_ty.clone(),
                                Repr::F64,
                                &Ty::Unknown,
                                Repr::F64,
                            );
                            call_args.push(self.materialise(arv, at, ar));
                        }
                        call_args.push(msg.clone());
                        let helper = self.witness_any_key_caller(member, n)?;
                        let call_rv = self.user_call(helper, call_args, Ty::Unknown, Repr::F64);
                        self.emit(StmtKind::Assign(Place::Local(out), call_rv));
                        self.terminate(Term::Goto(join));
                    }
                    self.start(default_bb);
                    let mut call_args = prefix_args;
                    for (&local, param_ty) in taken[req..max_pos].iter().zip(&target.params[req..max_pos]) {
                        let (arv, at, ar) = self.convert(
                            RValue::Use(Operand::Copy(Place::Local(local))),
                            param_ty.clone(),
                            Repr::F64,
                            &Ty::Unknown,
                            Repr::F64,
                        );
                        call_args.push(self.materialise(arv, at, ar));
                    }
                    call_args.push(msg);
                    let helper = self.witness_any_key_caller(member, max_pos)?;
                    let call_rv = self.user_call(helper, call_args, Ty::Unknown, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), call_rv));
                    self.terminate(Term::Goto(join));
                    self.start(join);
                    (RValue::Use(Operand::Copy(Place::Local(out))), Ty::Unknown, Repr::F64)
                }
            } else {
                let (value, ty, repr) = match receiver.inner() {
                    Ty::Dict(_) => {
                        let key = Operand::Const(Const::Str(self.intern(member)));
                        (self.record_value(recv.clone(), key), Ty::Unknown, Repr::F64)
                    }
                    Ty::Class(c)
                        if self.a.data_member(receiver, member).is_none()
                            && self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some()) =>
                    {
                        let key = Operand::Const(Const::Str(self.intern(member)));
                        let got = self.class_instance_proto_get(&recv, c, key)?;
                        (RValue::Use(got), Ty::Unknown, Repr::F64)
                    }
                    _ => self.member_value(recv.clone(), receiver, member, &Ty::Unknown)?,
                };
                if fast_unknown_call {
                    let (fn_rv, fn_ty, fn_r) = self.convert(value, ty, repr, &Ty::Unknown, Repr::F64);
                    let fn_val = self.materialise(fn_rv, fn_ty, fn_r);
                    let this_arg = if self.can_widen_to_unknown(receiver) {
                        let (trv, _, _) =
                            self.convert(RValue::Use(recv), receiver.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                        self.materialise(trv, Ty::Unknown, Repr::F64)
                    } else {
                        Operand::Const(Const::Undef)
                    };
                    let max_pos = target.params.len();
                    let req = target.required_count().min(max_pos);
                    let mut prefix_args = Vec::with_capacity(2 + max_pos);
                    prefix_args.push(fn_val);
                    prefix_args.push(this_arg);
                    for (&local, param_ty) in taken.iter().zip(&target.params).take(req) {
                        let (arv, at, ar) = self.convert(
                            RValue::Use(Operand::Copy(Place::Local(local))),
                            param_ty.clone(),
                            Repr::F64,
                            &Ty::Unknown,
                            Repr::F64,
                        );
                        prefix_args.push(self.materialise(arv, at, ar));
                    }
                    if req == max_pos {
                        let helper = self.witness_unknown_fn_caller(max_pos)?;
                        (self.user_call(helper, prefix_args, Ty::Unknown, Repr::F64), Ty::Unknown, Repr::F64)
                    } else {
                        let out = self.temp(Ty::Unknown, Repr::F64);
                        let join = self.fresh();
                        let default_bb = self.fresh();
                        let mut arms = Vec::with_capacity(max_pos - req);
                        let mut arm_bbs = Vec::with_capacity(max_pos - req);
                        for n in req..max_pos {
                            let bb = self.fresh();
                            arms.push((Const::Int(n as i64), bb));
                            arm_bbs.push((n, bb));
                        }
                        self.terminate(Term::Switch {
                            scrutinee: Operand::Copy(Place::Local(count)),
                            arms,
                            default: default_bb,
                        });
                        for (n, bb) in arm_bbs {
                            self.start(bb);
                            let mut call_args = prefix_args.clone();
                            for (&local, param_ty) in taken[req..n].iter().zip(&target.params[req..n]) {
                                let (arv, at, ar) = self.convert(
                                    RValue::Use(Operand::Copy(Place::Local(local))),
                                    param_ty.clone(),
                                    Repr::F64,
                                    &Ty::Unknown,
                                    Repr::F64,
                                );
                                call_args.push(self.materialise(arv, at, ar));
                            }
                            let helper = self.witness_unknown_fn_caller(n)?;
                            let call_rv = self.user_call(helper, call_args, Ty::Unknown, Repr::F64);
                            self.emit(StmtKind::Assign(Place::Local(out), call_rv));
                            self.terminate(Term::Goto(join));
                        }
                        self.start(default_bb);
                        let mut call_args = prefix_args;
                        for (&local, param_ty) in taken[req..max_pos].iter().zip(&target.params[req..max_pos]) {
                            let (arv, at, ar) = self.convert(
                                RValue::Use(Operand::Copy(Place::Local(local))),
                                param_ty.clone(),
                                Repr::F64,
                                &Ty::Unknown,
                                Repr::F64,
                            );
                            call_args.push(self.materialise(arv, at, ar));
                        }
                        let helper = self.witness_unknown_fn_caller(max_pos)?;
                        let call_rv = self.user_call(helper, call_args, Ty::Unknown, Repr::F64);
                        self.emit(StmtKind::Assign(Place::Local(out), call_rv));
                        self.terminate(Term::Goto(join));
                        self.start(join);
                        (RValue::Use(Operand::Copy(Place::Local(out))), Ty::Unknown, Repr::F64)
                    }
                } else {
                    let mut callable_sig = target.clone();
                    callable_sig.this_param = Some(Arc::new(Ty::Any));
                    let callable = Ty::Fn(Arc::new(callable_sig.clone()));
                    let (value, ty, repr) = self.adapt_one(value, ty, &callable, repr);
                    let callee = self.materialise(value, ty, repr);
                    let mut args = self.adapter_arguments(&input, &callable_sig, &[]);
                    args.insert(0, Operand::Const(Const::Undef));
                    self.with_receiver(&mut args, &callable_sig, recv, receiver);
                    (self.closure_call_n(Callee::Closure(callee), args,
                        Operand::Copy(Place::Local(count)), callable_sig.ret.clone(), Repr::F64),
                        callable_sig.ret.clone(), Repr::F64)
                }
            }
        } else if let Some(held) = held {
            let (value, ty, repr) = self.member_value(recv.clone(), receiver, member, held)?;
            let callable = Ty::Fn(Arc::new(source.clone()));
            let (value, ty, repr) = self.adapt_one(value, ty, &callable, repr);
            let callee = self.materialise(value, ty, repr);
            let mut args = self.adapter_arguments(&input, source, &[]);
            if source.this_param.is_some() {
                args.insert(0, Operand::Const(Const::Undef));
                self.with_receiver(&mut args, source, recv, receiver);
                (self.closure_call_n(Callee::Closure(callee), args,
                    Operand::Copy(Place::Local(count)), source.ret.clone(), Repr::F64),
                    source.ret.clone(), Repr::F64)
            } else {
                self.call_with_method_this(
                    callee,
                    args,
                    Operand::Copy(Place::Local(count)),
                    recv,
                    receiver,
                    &source.ret,
                )
            }
        } else {
            let Some(method) = crate::api::method(receiver, member) else {
                return err(self.file, self.span, "a witness entry needs a declared method");
            };
            match method.lower {
                crate::api::Lower::Rt(helper, spec) => {
                    let (reprs, repr) = crate::api::member_reprs(method, source.params.len())
                        .expect("a checked witness has a runtime signature");
                    // The table's own arguments, as a call written out would pass
                    // them: the receiver where the member names it and a default for
                    // a parameter the witness's signature leaves off.
                    let given = self.adapter_arguments(&input, source, &reprs);
                    let count = given.len();
                    let args = self.table_args(spec, &given, count, Some(&recv), Some(receiver), self.span, (method.surface, method.name), &source.ret)?;
                    (self.rt_call(helper, args, source.ret.clone(), repr), source.ret.clone(), repr)
                }
                crate::api::Lower::Args(f) => {
                    let passed: Vec<crate::build::lower::Passed<'a>> = if method.is_variadic {
                        input
                            .taken
                            .iter()
                            .map(|&local| {
                                crate::build::lower::Passed::Held(
                                    Operand::Copy(Place::Local(local)),
                                    self.body.ty_of(local).clone(),
                                    self.body.repr_of(local),
                                )
                            })
                            .collect()
                    } else {
                        let given = self.adapter_arguments(&input, source, &[]);
                        given
                            .into_iter()
                            .zip(&source.params)
                            .map(|(op, ty)| {
                                let r = op.local().map_or(Repr::F64, |l| self.body.repr_of(l));
                                crate::build::lower::Passed::Held(op, ty.clone(), r)
                            })
                            .collect()
                    };
                    let ret_repr = if source.ret.is_bool() { Repr::Int } else { Repr::F64 };
                    f(
                        self,
                        crate::build::lower::Args {
                            member: method,
                            passed,
                            recv: Some(recv),
                            recv_ty: receiver.clone(),
                            ty: source.ret.clone(),
                            repr: ret_repr,
                            span: self.span,
                        },
                    )?
                }
                _ => return err(self.file, self.span, "a witness entry needs a callable runtime method"),
            }
        };
        Ok(self.finish_adapter_body(rv, ret, repr, &target.ret))
    }
}
