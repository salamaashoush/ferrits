//! Member access: `a.b`, `a[i]`, and the optional chain that stops at the first
//! `null` rather than reading through it.

use std::sync::Arc;
use super::*;
use super::witness::MethodThis;

/// What a member read off a described box answers where the box holds none
/// of the types that declare the member.
#[derive(Clone, Copy)]
pub(in crate::build) enum DescribedMiss {
    Undefined,
    Runtime,
    /// Like `Runtime`, but binds class methods to their receiver (`MethodThis::Object`)
    /// for call-site lookups (`recv.prop(...)`) where `this` is supplied.
    RuntimeBound,
}

/// The type a getter defined on a function is held at: no parameters, and
/// an `unknown` answered, whatever it was written to answer.
pub(in crate::build) fn function_getter() -> Ty {
    Ty::Fn(Arc::new(crate::ty::FnTy::new(Vec::new(), Ty::Unknown)))
}

fn ll_size_align(ll: &str, ptr_bytes: u64) -> (u64, u64) {
    match ll {
        "i1" => (1, 1),
        "i32" => (4, 4),
        "double" | "i64" => (8, 8),
        _ => (ptr_bytes, ptr_bytes),
    }
}

/// Physical byte offset of an open shape's trailing `rest` pointer in `%S.<w>`,
/// matching `emit.rs`'s struct layout so open layouts with identical offsets
/// share one switch target block.
fn shape_rest_byte_offset(a: &Analysis, w: u32) -> Option<u64> {
    crate::infer::shape_rest_slot(a, w)?;
    let sh = a.shapes.get(w as usize)?;
    let ptr_bytes = a.target.ptr_bytes;
    let mut off = 0u64;
    let advance = |off: &mut u64, sz: u64, align: u64| {
        *off = (*off + align - 1) & !(align - 1);
        *off += sz;
    };
    for f in &sh.fields {
        let (sz, al) = ll_size_align(f.ty.ll_held(f.repr), ptr_bytes);
        advance(&mut off, sz, al);
    }
    let i32_words = crate::infer::shape_presence_words(a, w)
        + u32::from(crate::infer::shape_order_slot(a, w).is_some())
        + crate::infer::shape_log(a, w).map_or(0, |(_, words)| words);
    for _ in 0..i32_words {
        advance(&mut off, 4, 4);
    }
    Some((off + ptr_bytes - 1) & !(ptr_bytes - 1))
}

/// Physical byte offset of an open class's prefix `rest` pointer in `%C.<c>`,
/// matching `emit.rs`'s struct layout (`[vtable?], [presence...], rest, ...`).
fn class_rest_byte_offset(a: &Analysis, c: &str) -> Option<u64> {
    crate::infer::class_rest_slot(a, c)?;
    let ci = a.classes.get(c)?;
    let ptr_bytes = a.target.ptr_bytes;
    let prefix = if ci.polymorphic { ptr_bytes } else { 0 } + u64::from(ci.presence_words) * 4;
    Some((prefix + ptr_bytes - 1) & !(ptr_bytes - 1))
}

/// Root class of `c`'s inheritance hierarchy, matching `emit.rs::field_tbaa_name`
/// so two subclasses with identical layout prefix and root share both offset and
/// TBAA set.
fn class_root(a: &Analysis, c: &str) -> String {
    let mut root = c.to_string();
    while let Some(b) = a.classes.get(&root).and_then(|ci| ci.base.clone()) {
        root = b;
    }
    root
}

/// Exact LLVM field-type prefix up through `index` for a class field, rejecting
/// any narrowable `Repr::Int` numeric field whose physical width (`i32` vs `i64`)
/// is decided per-class in `emit.rs`.
fn class_field_prefix_lls(a: &Analysis, c: &str, index: usize) -> Option<Vec<&'static str>> {
    let ci = a.classes.get(c)?;
    let slice = ci.fields.get(..=index)?;
    let mut out = Vec::with_capacity(slice.len());
    for f in slice {
        if f.ty.is_num() && f.repr == Repr::Int {
            return None;
        }
        out.push(f.ty.ll_held(f.repr));
    }
    Some(out)
}

/// Equivalence key for deduplicating identical arms in `build_desc_member_getter_body`
/// into one shared target MIR block without changing TBAA sets or runtime semantics.
#[derive(PartialEq, Eq, Hash)]
enum DescGetArmKey {
    ConstStr(u32),
    ConstBool(bool),
    ConstInt(i64),
    ConstF64(u64),
    ConstNull,
    ConstUndef,
    ProtoGlobal {
        owner: String,
        ty: Ty,
        repr: Repr,
    },
    FnProp {
        declared: bool,
    },
    StrLen,
    ClassField {
        root: String,
        index: u32,
        polymorphic: bool,
        presence_words: u32,
        open: bool,
        prefix_lls: Vec<&'static str>,
        ty: Ty,
        repr: Repr,
    },
}

pub(in crate::build) struct RawAssertedMember {
    pub rv: RValue,
    pub ty: Ty,
    pub repr: Repr,
    pub narrow_target: Option<Ty>,
}

impl<'a> Builder<'a> {
    /// Program-wide shared overflow-dict fallback helper for described member reads.
    ///
    /// - `mode == 0`: `ts.desc.rest_get(subject, key)` — `subject` is already known
    ///   to be a non-null described box; switches on `DescId` over every shape/class
    ///   with a rest slot and returns `undefined` on default.
    /// - `mode == 1`: `ts.desc.rest_get.1(subject, key)` — checks `is_desc(subject)`
    ///   first, delegating to `ts.desc.rest_get` or returning `undefined`.
    /// - `mode == 2`: `ts.desc.rest_get.2(subject, key)` — checks `is_desc(subject)`
    ///   first, delegating to `ts.desc.rest_get` or calling `ts_unknown_member`.
    fn desc_rest_getter(&mut self, mode: u8) -> R<String> {
        if let Some(name) = self.desc_rest_getters.get(&mode) {
            return Ok(name.clone());
        }
        let name = if mode == 0 {
            "ts.desc.rest_get".to_string()
        } else {
            format!("ts.desc.rest_get.{mode}")
        };
        self.desc_rest_getters.insert(mode, name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::DescRestGetter {
                name: name.clone(),
                mode,
            });
            return Ok(name);
        }
        match self.build_desc_rest_getter_body(&name, mode) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.desc_rest_getters.remove(&mode);
                Err(e)
            }
        }
    }

    fn desc_rest_fresh_fn_helper(&mut self) -> String {
        let name = "ts.desc.rest_get.fresh_fn".to_string();
        if !self.lifted.insert(name.clone()) {
            return name;
        }
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        self.body.cold = true;
        self.body.noinline = true;
        let subject_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key_l = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.extend([subject_l, key_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let subject = Operand::Copy(Place::Local(subject_l));
        let key = Operand::Copy(Place::Local(key_l));
        let tag = self.desc_tag(&Ty::Unknown);
        let is_fn = self.into_temp(
            RValue::DescIs {
                value: subject.clone(),
                ask: crate::mir::DescAsk::Word("function"),
                tag,
            },
            Ty::Bool,
            Repr::Int,
        );
        let (read_fn_bb, miss_bb) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: is_fn, then: read_fn_bb, else_: miss_bb });
        self.start(read_fn_bb);
        let fn_ty = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
        let raw = self.borrow_temp(
            RValue::SumGet {
                value: subject,
                ty: fn_ty.clone(),
                slot: crate::ty::SumSlot::Desc,
            },
            fn_ty,
            Repr::F64,
            subject_l,
        );
        let fp = self.rt_call(
            "ts_function_property_get",
            vec![raw, key, Operand::Const(Const::Int(1))],
            Ty::Unknown,
            Repr::F64,
        );
        let res = self.materialise(fp, Ty::Unknown, Repr::F64);
        self.terminate(Term::Return(Some(res)));
        self.start(miss_bb);
        let (rv_u, _, _) = self.convert(
            RValue::Use(Operand::Const(Const::Undef)),
            Ty::Undef,
            Repr::F64,
            &Ty::Unknown,
            Repr::F64,
        );
        let undef = self.materialise(rv_u, Ty::Unknown, Repr::F64);
        self.terminate(Term::Return(Some(undef)));
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        self.extra.push(body);
        name
    }

    pub(in crate::build) fn build_desc_rest_getter_body(&mut self, name: &str, mode: u8) -> R<Body> {
        let inner = if mode != 0 { Some(self.desc_rest_getter(0)?) } else { None };
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (Ty::Unknown, Repr::F64));
        // Keep the hot shared `ts.desc.rest_get` dispatcher (`mode == 0`) off
        // `optsize minsize` (while `noinline` prevents MIR inlining) so LLVM
        // emits aligned entries and tail-calls without callee-saved spills.
        self.body.small = mode != 0;
        self.body.noinline = mode == 0;
        let subject_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key_l = self.body.new_local(Ty::Str, Repr::F64, None);
        self.body.params.extend([subject_l, key_l]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let subject = Operand::Copy(Place::Local(subject_l));
            let key = Operand::Copy(Place::Local(key_l));
            if let Some(inner) = inner {
                let tag = self.into_temp(RValue::SumTag(subject.clone()), Ty::Num, Repr::Int);
                let boxed = Operand::Const(Const::Int(i64::from(self.desc_tag(&Ty::Unknown))));
                let is = self.into_temp(RValue::Binary(BinOp::Eq, tag, boxed), Ty::Bool, Repr::Int);
                let present = self.into_temp(
                    RValue::Binary(BinOp::Ne, subject.clone(), Operand::Const(Const::Null)),
                    Ty::Bool,
                    Repr::Int,
                );
                let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is, present), Ty::Bool, Repr::Int);
                let (is_desc, not_desc) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: both, then: is_desc, else_: not_desc });
                self.start(is_desc);
                let rv = self.user_call(inner, vec![subject.clone(), key.clone()], Ty::Unknown, Repr::F64);
                let res = self.materialise(rv, Ty::Unknown, Repr::F64);
                self.terminate(Term::Return(Some(res)));
                self.start(not_desc);
                let rv = if mode == 2 {
                    self.rt_call("ts_unknown_member", vec![subject, key], Ty::Unknown, Repr::F64)
                } else {
                    self.convert(
                        RValue::Use(Operand::Const(Const::Undef)),
                        Ty::Undef,
                        Repr::F64,
                        &Ty::Unknown,
                        Repr::F64,
                    )
                    .0
                };
                let res = self.materialise(rv, Ty::Unknown, Repr::F64);
                self.terminate(Term::Return(Some(res)));
                return Ok(());
            }
            let out = self.temp(Ty::Unknown, Repr::F64);
            let miss_bb = self.fresh();
            let join = self.fresh();
            // Collect all live described open shapes (splitting direct
            // non-widened shapes from widened shapes with deduplicated live
            // wider open layouts), open classes, and boxed function `DescId`s
            // into a single O(1) `DescId` switch, grouping layouts sharing the
            // same `(rest_byte_offset, is_class)` into one target block so
            // `try_emit_switch_lut` emits a compact O(1) LUT jump with zero RC
            // traffic on the borrowed receiver/rest pointer.
            let mut direct_open_shapes: Vec<(i64, u32)> = Vec::new();
            let mut widened_open_shapes: Vec<(i64, u32)> = Vec::new();
            let mut open_layouts: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
            let mut rest_only_classes: Vec<(i64, String)> = Vec::new();
            let mut ip_classes: Vec<(i64, String, bool)> = Vec::new();
            let mut fn_ids: Vec<i64> = Vec::new();
            for (id, holder) in self.live_described_ids() {
                match holder {
                    Ty::Shape(s) if crate::infer::shape_rest_slot(self.a, *s).is_some() => {
                        if let Some(wider) = self.a.widened.get(s) {
                            widened_open_shapes.push((id, *s));
                            open_layouts.insert(*s);
                            for &w in wider.iter() {
                                if matches!(self.a.shape_ty(w), Ty::Shape(_))
                                    && crate::infer::shape_rest_slot(self.a, w).is_some()
                                    && self.live_shapes_filter.as_ref().is_none_or(|live| live.contains(&w))
                                {
                                    open_layouts.insert(w);
                                }
                            }
                        } else {
                            direct_open_shapes.push((id, *s));
                        }
                    }
                    Ty::Class(c) => {
                        let has_rest = crate::infer::class_rest_slot(self.a, c).is_some();
                        let has_ip = self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some());
                        if has_ip {
                            ip_classes.push((id, c.clone(), has_rest));
                        } else if has_rest {
                            rest_only_classes.push((id, c.clone()));
                        }
                    }
                    Ty::Fn(_) => {
                        fn_ids.push(id);
                    }
                    _ => {}
                }
            }
            let cached_len = self.described_ids_slice().len();
            let total_desc_len = (cached_len + self.fresh_descs.len()) as i64;
            let any_fn = !fn_ids.is_empty();
            let any_shared_rest = !direct_open_shapes.is_empty()
                || !widened_open_shapes.is_empty()
                || !rest_only_classes.is_empty();
            if any_shared_rest || !ip_classes.is_empty() || any_fn {
                let id_val = self.into_temp(RValue::DescId(subject.clone()), Ty::Num, Repr::Int);
                let mut arms: Vec<(Const, BlockId)> = Vec::new();
                let mut direct_shape_groups: std::collections::BTreeMap<u64, (BlockId, u32)> =
                    std::collections::BTreeMap::new();
                for (did, s) in direct_open_shapes {
                    let off = shape_rest_byte_offset(self.a, s).expect("open shape");
                    let bb = direct_shape_groups.entry(off).or_insert_with(|| (self.fresh(), s)).0;
                    arms.push((Const::Int(did), bb));
                }
                let shape_bb = if !widened_open_shapes.is_empty() {
                    let bb = self.fresh();
                    for (did, _) in &widened_open_shapes {
                        arms.push((Const::Int(*did), bb));
                    }
                    Some((bb, widened_open_shapes[0].1))
                } else {
                    None
                };
                let mut rest_class_groups: std::collections::BTreeMap<u64, (BlockId, String)> =
                    std::collections::BTreeMap::new();
                for (did, c) in rest_only_classes {
                    let off = class_rest_byte_offset(self.a, &c).expect("open class");
                    let bb = rest_class_groups.entry(off).or_insert_with(|| (self.fresh(), c)).0;
                    arms.push((Const::Int(did), bb));
                }
                let mut ip_class_arms: Vec<(BlockId, String, bool)> = Vec::new();
                for (did, c, has_rest) in ip_classes {
                    let bb = self.fresh();
                    arms.push((Const::Int(did), bb));
                    ip_class_arms.push((bb, c, has_rest));
                }
                let read_fn = if any_fn {
                    let bb = self.fresh();
                    for did in fn_ids {
                        arms.push((Const::Int(did), bb));
                    }
                    Some(bb)
                } else {
                    None
                };
                let default_bb = if any_fn { self.fresh() } else { miss_bb };
                self.terminate(Term::Switch { scrutinee: id_val.clone(), arms, default: default_bb });

                let shared_rest = if any_shared_rest {
                    let held = crate::infer::rest_ty();
                    let rest_out = self.temp(held.clone(), Repr::F64);
                    self.body.locals[rest_out as usize].borrowed = true;
                    self.body.locals[rest_out as usize].borrows = Some(subject_l);
                    let read_bb = self.fresh();
                    Some((held, rest_out, read_bb))
                } else {
                    None
                };
                if let Some((_, rest_out, read_bb)) = shared_rest.as_ref() {
                    let rest_out = *rest_out;
                    let read_bb = *read_bb;
                    for (bb, rep_s) in direct_shape_groups.into_values() {
                        self.start(bb);
                        let sty = Ty::Shape(rep_s);
                        let raw_op = self.borrow_temp(
                            RValue::SumGet {
                                value: subject.clone(),
                                ty: sty.clone(),
                                slot: crate::ty::SumSlot::Desc,
                            },
                            sty,
                            Repr::F64,
                            subject_l,
                        );
                        let base = raw_op.local().expect("borrowed shape");
                        let index = crate::infer::shape_rest_slot(self.a, rep_s).expect("open shape");
                        let rv = RValue::Load(Place::Field {
                            base,
                            index,
                            owner: FieldOwner::Shape(rep_s),
                        });
                        self.emit(StmtKind::Assign(Place::Local(rest_out), rv));
                        self.terminate(Term::Goto(read_bb));
                    }
                }
                if let (Some((bb, first_shape)), Some((_, rest_out, read_bb))) = (shape_bb, shared_rest.as_ref()) {
                    let rest_out = *rest_out;
                    let read_bb = *read_bb;
                    self.start(bb);
                    let raw_ty = Ty::Shape(first_shape);
                    let raw_op = self.borrow_temp(
                        RValue::SumGet {
                            value: subject.clone(),
                            ty: Ty::Described,
                            slot: crate::ty::SumSlot::Desc,
                        },
                        raw_ty,
                        Repr::F64,
                        subject_l,
                    );
                    let which = self.into_temp(RValue::UnionIndex(raw_op.clone()), Ty::Num, Repr::Int);
                    let mut layout_groups: std::collections::BTreeMap<u64, (BlockId, u32)> =
                        std::collections::BTreeMap::new();
                    let mut switch_arms: Vec<(Const, BlockId)> = Vec::new();
                    for w in open_layouts {
                        let Some(lid) = self.a.layout_id(&FieldOwner::Shape(w)) else { continue };
                        let off = shape_rest_byte_offset(self.a, w).expect("open layout");
                        let lbb = layout_groups.entry(off).or_insert_with(|| (self.fresh(), w)).0;
                        switch_arms.push((Const::Int(i64::from(lid)), lbb));
                    }
                    self.terminate(Term::Switch { scrutinee: which, arms: switch_arms, default: miss_bb });
                    for (lbb, rep_w) in layout_groups.into_values() {
                        self.start(lbb);
                        let index = crate::infer::shape_rest_slot(self.a, rep_w).expect("open layout");
                        let at = self.borrow_temp(RValue::Use(raw_op.clone()), Ty::Shape(rep_w), Repr::F64, subject_l);
                        let at_local = at.local().expect("borrowed shape");
                        let rv = RValue::Load(Place::Field { base: at_local, index, owner: FieldOwner::Shape(rep_w) });
                        self.emit(StmtKind::Assign(Place::Local(rest_out), rv));
                        self.terminate(Term::Goto(read_bb));
                    }
                }
                if let Some((_, rest_out, read_bb)) = shared_rest.as_ref() {
                    let rest_out = *rest_out;
                    let read_bb = *read_bb;
                    for (bb, class) in rest_class_groups.into_values() {
                        self.start(bb);
                        let cty = Ty::Class(class.clone());
                        let object = self.borrow_temp(
                            RValue::SumGet {
                                value: subject.clone(),
                                ty: cty.clone(),
                                slot: crate::ty::SumSlot::Desc,
                            },
                            cty,
                            Repr::F64,
                            subject_l,
                        );
                        let base = object.local().expect("borrowed class");
                        let slot = crate::infer::class_rest_slot(self.a, &class).expect("open class");
                        let rv = RValue::Load(Place::Field {
                            base,
                            index: slot,
                            owner: FieldOwner::Class(class),
                        });
                        self.emit(StmtKind::Assign(Place::Local(rest_out), rv));
                        self.terminate(Term::Goto(read_bb));
                    }
                }
                if let Some((held, rest_out, read_bb)) = shared_rest {
                    self.start(read_bb);
                    let rest = Operand::Copy(Place::Local(rest_out));
                    let has = self.into_temp(
                        RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let look = self.fresh();
                    self.terminate(Term::If { cond: has, then: look, else_: miss_bb });
                    self.start(look);
                    let record_ty = held.inner().clone();
                    let (record, _, _) = self.convert(RValue::Use(rest), held, Repr::F64, &record_ty, Repr::F64);
                    let record = self.borrow_temp(record, record_ty, Repr::F64, subject_l);
                    self.rest_dict_read_into(record, key.clone(), out, join);
                }
                for (bb, class, has_rest) in ip_class_arms {
                    self.start(bb);
                    let cty = Ty::Class(class.clone());
                    let object = self.borrow_temp(
                        RValue::SumGet {
                            value: subject.clone(),
                            ty: cty.clone(),
                            slot: crate::ty::SumSlot::Desc,
                        },
                        cty,
                        Repr::F64,
                        subject_l,
                    );
                    if has_rest {
                        let base = object.local().expect("borrowed class");
                        let slot = crate::infer::class_rest_slot(self.a, &class).expect("open class");
                        let held_ty = crate::infer::rest_ty();
                        let rest = self.borrow_temp(
                            RValue::Load(Place::Field {
                                base,
                                index: slot,
                                owner: FieldOwner::Class(class.clone()),
                            }),
                            held_ty.clone(),
                            Repr::F64,
                            subject_l,
                        );
                        let has = self.into_temp(
                            RValue::Binary(BinOp::Ne, rest.clone(), Operand::Const(Const::Undef)),
                            Ty::Bool,
                            Repr::Int,
                        );
                        let (check_rest, read_rest, proto_bb) = (self.fresh(), self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: has, then: check_rest, else_: proto_bb });
                        self.start(check_rest);
                        let record_ty = held_ty.inner().clone();
                        let (record, _, _) =
                            self.convert(RValue::Use(rest), held_ty, Repr::F64, &record_ty, Repr::F64);
                        let record = self.borrow_temp(record, record_ty, Repr::F64, subject_l);
                        let in_rest = self.rt_call(
                            "ts_map_has_str",
                            vec![record.clone(), key.clone()],
                            Ty::Bool,
                            Repr::Int,
                        );
                        let in_rest = self.into_temp(in_rest, Ty::Bool, Repr::Int);
                        self.terminate(Term::If { cond: in_rest, then: read_rest, else_: proto_bb });
                        self.start(read_rest);
                        self.rest_dict_read_into(record, key.clone(), out, join);
                        self.start(proto_bb);
                        let pv = self.class_instance_proto_get(&object, &class, key.clone())?;
                        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(pv)));
                        self.terminate(Term::Goto(join));
                    } else {
                        let pv = self.class_instance_proto_get(&object, &class, key.clone())?;
                        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(pv)));
                        self.terminate(Term::Goto(join));
                    }
                }
                if let Some(read_fn_bb) = read_fn {
                    let fresh_fn_helper = self.desc_rest_fresh_fn_helper();
                    self.start(default_bb);
                    let is_fresh = self.into_temp(
                        RValue::Binary(BinOp::Ge, id_val, Operand::Const(Const::Int(total_desc_len))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let check_fresh_fn = self.fresh();
                    self.terminate(Term::If { cond: is_fresh, then: check_fresh_fn, else_: miss_bb });
                    // Tail-call the cold fresh-fn helper so `ts.desc.rest_get`
                    // has zero non-tail calls on the common path and avoids
                    // saving callee-saved registers in its prologue.
                    self.start(check_fresh_fn);
                    let rv = self.user_call(
                        fresh_fn_helper,
                        vec![subject.clone(), key.clone()],
                        Ty::Unknown,
                        Repr::F64,
                    );
                    let res = self.materialise(rv, Ty::Unknown, Repr::F64);
                    self.terminate(Term::Return(Some(res)));
                    self.start(read_fn_bb);
                    let fn_ty = Ty::Fn(Arc::new(crate::ty::FnTy::any_fn()));
                    let raw = self.borrow_temp(
                        RValue::SumGet {
                            value: subject,
                            ty: fn_ty.clone(),
                            slot: crate::ty::SumSlot::Desc,
                        },
                        fn_ty,
                        Repr::F64,
                        subject_l,
                    );
                    let fp = self.rt_call(
                        "ts_function_property_get",
                        vec![raw, key, Operand::Const(Const::Int(1))],
                        Ty::Unknown,
                        Repr::F64,
                    );
                    self.emit(StmtKind::Assign(Place::Local(out), fp));
                    self.terminate(Term::Goto(join));
                }
            } else {
                self.terminate(Term::Goto(miss_bb));
            }
            self.start(miss_bb);
            let (rv_u, _, _) = self.convert(
                RValue::Use(Operand::Const(Const::Undef)),
                Ty::Undef,
                Repr::F64,
                &Ty::Unknown,
                Repr::F64,
            );
            self.emit(StmtKind::Assign(Place::Local(out), rv_u));
            self.terminate(Term::Goto(join));
            self.start(join);
            self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// Outlined per-`(prop, mode)` described member getter `ts.desc.get.<N>`:
    /// O(1) `DescId` switch over every described type declaring `prop`, delegating
    /// described misses to the single shared `ts.desc.rest_get`.
    fn desc_member_getter(&mut self, prop: &str, mode: u8, any_rest: bool) -> R<String> {
        let cache_key = (prop.to_string(), mode);
        if let Some(name) = self.desc_member_getters.get(&cache_key) {
            return Ok(name.clone());
        }
        let name = format!("ts.desc.get.{}", self.desc_member_getters.len());
        self.desc_member_getters.insert(cache_key.clone(), name.clone());
        if self.defer_witnesses {
            self.defer_helper(crate::build::DeferredHelper::DescMemberGetter {
                name: name.clone(),
                prop: prop.to_string(),
                mode,
                any_rest,
            });
            return Ok(name);
        }
        match self.build_desc_member_getter_body(&name, prop, mode, any_rest) {
            Ok(body) => {
                self.extra.push(body);
                Ok(name)
            }
            Err(e) => {
                self.desc_member_getters.remove(&cache_key);
                Err(e)
            }
        }
    }

    /// Classify a described holder whose `prop` read in `build_desc_member_getter_body`
    /// lowers to an identical, TBAA-compatible MIR sequence so matching `DescId`s can
    /// jump to one shared target block.
    fn desc_get_arm_key(&mut self, holder: &Ty, prop: &str, mode: u8) -> Option<DescGetArmKey> {
        if prop == "constructor" {
            return None;
        }
        let widened = holder.inner().widen_lits();
        let base = crate::infer::Infer::member_receiver(self.a, widened, prop);
        if prop == "length"
            && base == Ty::Str
            && matches!(holder, Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
            && self.string_props_with(prop).is_none()
        {
            return Some(DescGetArmKey::StrLen);
        }
        if base != *holder {
            return None;
        }
        if let Ty::Fn(signature) = &base {
            if crate::infer::class_constructed(signature)
                .is_some_and(|class| self.a.static_member(&class, prop).is_some())
            {
                return None;
            }
            let declared = signature
                .properties
                .is_some_and(|shape| self.a.shapes[shape as usize].field(prop).is_some());
            if prop == "prototype" || declared {
                return Some(DescGetArmKey::FnProp { declared });
            }
            return None;
        }
        if self.a.ext_property(&base, prop, false).is_some()
            || crate::api::property_on(&base, prop).is_some()
        {
            return None;
        }
        let Ty::Class(cls) = &base else {
            return None;
        };
        let info = self.a.classes.get(cls)?;
        if info.getters.contains_key(prop) {
            return None;
        }
        if let Some(index) = info.fields.iter().position(|f| f.name == prop) {
            if self.a.receiver_field(cls, prop).is_some() {
                return None;
            }
            let prefix_lls = class_field_prefix_lls(self.a, cls, index)?;
            let f = &info.fields[index];
            return Some(DescGetArmKey::ClassField {
                root: class_root(self.a, cls),
                index: index as u32,
                polymorphic: info.polymorphic,
                presence_words: info.presence_words,
                open: info.open,
                prefix_lls,
                ty: f.ty.clone(),
                repr: f.repr,
            });
        }
        if let Some((owner, f)) = self.a.proto_slot(cls, prop) {
            if let Some(rv) = self.proto_slot_const(&owner, &f) {
                return match rv {
                    RValue::Use(Operand::Const(Const::Str(sid))) => Some(DescGetArmKey::ConstStr(sid)),
                    RValue::Use(Operand::Const(Const::Bool(b))) => Some(DescGetArmKey::ConstBool(b)),
                    RValue::Use(Operand::Const(Const::Int(n))) => Some(DescGetArmKey::ConstInt(n)),
                    RValue::Use(Operand::Const(Const::F64(bits))) => Some(DescGetArmKey::ConstF64(bits)),
                    RValue::Use(Operand::Const(Const::Null)) => Some(DescGetArmKey::ConstNull),
                    RValue::Use(Operand::Const(Const::Undef)) => Some(DescGetArmKey::ConstUndef),
                    _ => None,
                };
            }
            return Some(DescGetArmKey::ProtoGlobal { owner, ty: f.ty, repr: f.repr });
        }
        let _ = mode;
        if info.own_slot(prop).is_none()
            && !info.methods.contains_key(prop)
            && crate::infer::class_rest_slot(self.a, cls).is_none()
            && info.instance_proto.is_none()
            && self.a.member_under(cls, prop).is_none()
        {
            return Some(DescGetArmKey::ConstUndef);
        }
        None
    }

    pub(in crate::build) fn build_desc_member_getter_body(
        &mut self,
        name: &str,
        prop: &str,
        mode: u8,
        any_rest: bool,
    ) -> R<Body> {
        let has_rest = any_rest
            || self
                .described_ids_slice()
                .iter()
                .chain(self.fresh_descs.iter())
                .any(|t| matches!(t, Ty::Fn(_)));
        let rest_fn = if has_rest { Some(self.desc_rest_getter(0)?) } else { None };
        let saved = self.swap_out();
        self.body = Body::new(name.to_string(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let subject_l = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(subject_l);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = (|| -> R<()> {
            let subject = Operand::Copy(Place::Local(subject_l));
            if mode != 0 {
                let tag = self.into_temp(RValue::SumTag(subject.clone()), Ty::Num, Repr::Int);
                let boxed = Operand::Const(Const::Int(i64::from(self.desc_tag(&Ty::Unknown))));
                let is = self.into_temp(RValue::Binary(BinOp::Eq, tag, boxed), Ty::Bool, Repr::Int);
                let present = self.into_temp(
                    RValue::Binary(BinOp::Ne, subject.clone(), Operand::Const(Const::Null)),
                    Ty::Bool,
                    Repr::Int,
                );
                let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is, present), Ty::Bool, Repr::Int);
                let (is_desc, not_desc) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: both, then: is_desc, else_: not_desc });
                self.start(not_desc);
                if prop == "constructor" && mode >= 2 {
                    let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
                    let (rv, test_ty, tr) = self.instance_value_test(subject.clone(), &Ty::Unknown, &dict_ty)?;
                    let is_dict = self.materialise(rv, test_ty, tr);
                    let (dict_bb, rt_bb) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: is_dict, then: dict_bb, else_: rt_bb });
                    self.start(dict_bb);
                    let dict_rv = self.sum_get(&Ty::Unknown, &dict_ty, subject.clone());
                    let dict_val = self.into_temp(dict_rv, dict_ty.clone(), Repr::F64);
                    let (rv, _, _) = self.constructor_of_dict(
                        dict_val,
                        &dict_ty,
                        Some(subject.clone()),
                        &Ty::Unknown,
                        Repr::F64,
                        Span::default(),
                    )?;
                    let res = self.materialise(rv, Ty::Unknown, Repr::F64);
                    self.terminate(Term::Return(Some(res)));
                    self.start(rt_bb);
                }
                let rv = if mode >= 2 {
                    let key = Operand::Const(Const::Str(self.intern(prop)));
                    self.rt_call("ts_unknown_member", vec![subject.clone(), key], Ty::Unknown, Repr::F64)
                } else {
                    self.convert(
                        RValue::Use(Operand::Const(Const::Undef)),
                        Ty::Undef,
                        Repr::F64,
                        &Ty::Unknown,
                        Repr::F64,
                    )
                    .0
                };
                let res = self.materialise(rv, Ty::Unknown, Repr::F64);
                self.terminate(Term::Return(Some(res)));
                self.start(is_desc);
            }
            let out = self.temp(Ty::Unknown, Repr::F64);
            let join = self.fresh();
            let default = self.fresh();
            let id = self.into_temp(RValue::DescId(subject.clone()), Ty::Num, Repr::Int);
            let matched: Vec<(i64, Ty)> = self
                .live_described_ids()
                .filter(|(_, ty)| self.described_holds(ty, prop))
                .map(|(i, ty)| (i, ty.clone()))
                .collect();
            let mut arms: Vec<(Const, BlockId)> = Vec::with_capacity(matched.len());
            let mut plan: Vec<(BlockId, Ty)> = Vec::with_capacity(matched.len());
            let mut shared: HashMap<DescGetArmKey, BlockId> = HashMap::default();
            for (id_val, ty) in matched {
                if let Some(key) = self.desc_get_arm_key(&ty, prop, mode) {
                    let b = *shared.entry(key).or_insert_with(|| {
                        let b = self.fresh();
                        plan.push((b, ty.clone()));
                        b
                    });
                    arms.push((Const::Int(id_val), b));
                } else {
                    let b = self.fresh();
                    arms.push((Const::Int(id_val), b));
                    plan.push((b, ty));
                }
            }
            let distinct_arms = plan.len();
            self.terminate(Term::Switch { scrutinee: id, arms, default });
            for (arm_bb, holder) in plan {
                self.start(arm_bb);
                let object = self.borrow_temp(
                    RValue::SumGet {
                        value: subject.clone(),
                        ty: holder.clone(),
                        slot: crate::ty::SumSlot::Desc,
                    },
                    holder.clone(),
                    Repr::F64,
                    subject_l,
                );
                let (rv, t, r) = if mode == 3
                    && let Ty::Class(cls) = &holder
                    && let Some(info) = self.a.classes.get(cls)
                    && !info.getters.contains_key(prop)
                    && info.field(prop).is_none()
                    && self.a.proto_slot(cls, prop).is_none()
                    && (info.own_slot(prop).is_some() || info.methods.contains_key(prop))
                {
                    self.class_method_value(
                        cls,
                        prop,
                        object,
                        &Ty::Unknown,
                        Repr::F64,
                        Span::default(),
                        MethodThis::Object,
                    )?
                } else {
                    self.member_on_as(
                        (object, holder, Repr::F64),
                        prop,
                        Ty::Unknown,
                        Repr::F64,
                        None,
                        Span::default(),
                    )?
                };
                let (rv, _, _) = self.convert(rv, t, r, &Ty::Unknown, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
            }
            self.start(default);
            if let Some(rest_fn) = rest_fn {
                let key = Operand::Const(Const::Str(self.intern(prop)));
                let rv = self.user_call(rest_fn, vec![subject, key], Ty::Unknown, Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            } else {
                let (rv, _, _) = self.convert(
                    RValue::Use(Operand::Const(Const::Undef)),
                    Ty::Undef,
                    Repr::F64,
                    &Ty::Unknown,
                    Repr::F64,
                );
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            }
            self.terminate(Term::Goto(join));
            self.start(join);
            self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
            // Allow small live getters (`<= 24` distinct target blocks and
            // compact block count) to emit normal inlineable IR without
            // `optsize minsize` / `compact_rc`, while keeping high-cardinality
            // dispatchers compact.
            self.body.small = !(distinct_arms <= 24 && self.body.blocks.len() <= 64);
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    fn described_member_read_impl(
        &mut self, subject: &Operand, of: &Ty, prop: &str, otherwise: DescribedMiss,
    ) -> R<(RValue, Ty, Repr)> {
        let mode: u8 = match otherwise {
            DescribedMiss::Undefined if !matches!(of.inner(), Ty::Unknown | Ty::Any) => 0,
            DescribedMiss::Undefined => 1,
            DescribedMiss::Runtime => 2,
            DescribedMiss::RuntimeBound => 3,
        };
        let ids = self.described_ids_slice();
        let any_holder = ids.iter().any(|t| self.described_holds(t, prop))
            || (prop == "constructor"
                && mode >= 2
                && self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some());
        let any_rest = ids
            .iter()
            .chain(self.fresh_descs.iter())
            .any(|t| match t {
                Ty::Fn(_) => true,
                Ty::Shape(i) => crate::infer::shape_rest_slot(self.a, *i).is_some(),
                Ty::Class(c) => {
                    crate::infer::class_rest_slot(self.a, c).is_some()
                        || self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                }
                _ => false,
            })
            || (self.defer_witnesses && !self.a.described.is_empty());
        if !any_holder {
            if any_rest {
                let getter = self.desc_rest_getter(mode.min(2))?;
                let key = Operand::Const(Const::Str(self.intern(prop)));
                let rv = self.user_call(getter, vec![subject.clone(), key], Ty::Unknown, Repr::F64);
                return Ok((rv, Ty::Unknown, Repr::F64));
            }
            let rv = match otherwise {
                DescribedMiss::Undefined => {
                    self.convert(
                        RValue::Use(Operand::Const(Const::Undef)),
                        Ty::Undef,
                        Repr::F64,
                        &Ty::Unknown,
                        Repr::F64,
                    )
                    .0
                }
                DescribedMiss::Runtime | DescribedMiss::RuntimeBound => {
                    let key = Operand::Const(Const::Str(self.intern(prop)));
                    self.rt_call("ts_unknown_member", vec![subject.clone(), key], Ty::Unknown, Repr::F64)
                }
            };
            return Ok((rv, Ty::Unknown, Repr::F64));
        }
        let getter = self.desc_member_getter(prop, mode, any_rest)?;
        // Inline fast-path for `.done` on `iter_step_shape`
        // (`{ done: boolean, value: unknown }`) so hot generator/iterator
        // loops bypass the outlined `ts.desc.get` switch on hit. `.value`
        // stays a direct `ts.desc.get.*` call so CSE and the emitter's
        // monomorphic TLS `FieldUnknownDup` IC cover both `IteratorResult.value`
        // and non-iterator `.value` reads (e.g. `Exit.value`) without a
        // mispredicted `IteratorResult` check.
        let iter_step_fast = if prop == "done"
            && matches!(of.inner(), Ty::Unknown | Ty::Any)
            && let Some(sid) = self.a.iter_step_shape
            && !self.a.widened_layout(sid)
            && !self.a.widened.contains_key(&sid)
            && self.known_desc_id(&Ty::Shape(sid)).is_some()
        {
            self.a.shapes.get(sid as usize).and_then(|shape| {
                shape
                    .fields
                    .iter()
                    .enumerate()
                    .find(|(_, f)| f.name == prop && !f.optional)
                    .map(|(idx, f)| (sid, idx as u32, f.ty.clone(), f.repr))
            })
        } else {
            None
        };
        if let Some((sid, idx, field_ty, field_repr)) = iter_step_fast {
            let step_ty = Ty::Shape(sid);
            let tag = self.desc_tag(&Ty::Unknown);
            let is_step = self.into_temp(
                RValue::DescIs {
                    value: subject.clone(),
                    ask: crate::mir::DescAsk::Exact(step_ty.clone()),
                    tag,
                },
                Ty::Bool,
                Repr::Int,
            );
            let out = self.temp(Ty::Unknown, Repr::F64);
            let (hit, miss, join) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_step, then: hit, else_: miss });

            self.start(hit);
            let raw_rv = RValue::SumGet {
                value: subject.clone(),
                ty: step_ty,
                slot: crate::ty::SumSlot::Desc,
            };
            let raw = match subject.local() {
                Some(sl) => self.borrow_temp(raw_rv, Ty::Shape(sid), Repr::F64, sl),
                None => self.into_temp(raw_rv, Ty::Shape(sid), Repr::F64),
            };
            let raw_local = raw.local().expect("temp local");
            let place = Place::Field {
                base: raw_local,
                index: idx,
                owner: FieldOwner::Shape(sid),
            };
            let (conv, _, _) =
                self.convert(RValue::Load(place), field_ty, field_repr, &Ty::Unknown, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(out), conv));
            self.terminate(Term::Goto(join));

            self.start(miss);
            let fallback = self.user_call(getter, vec![subject.clone()], Ty::Unknown, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(out), fallback));
            self.terminate(Term::Goto(join));

            self.start(join);
            return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Unknown, Repr::F64));
        }
        let rv = self.user_call(getter, vec![subject.clone()], Ty::Unknown, Repr::F64);
        Ok((rv, Ty::Unknown, Repr::F64))
    }

    /// Dispatch an operation using the existing sum tag or object layout id.
    /// The receiver is evaluated once; only the selected arm executes.
    /// A member read off whatever a described box holds, as the checker's
    /// `unknown`: each class or layout the program boxes that declares it is
    /// asked for by the id the box carries. `otherwise` is what a value none
    /// of them is answers: `undefined`, or for a whole `unknown`, the read
    /// its other five shapes answer.
    pub(in crate::build) fn described_member_read(
        &mut self, subject: &Operand, of: &Ty, prop: &str, _node: NodeId, _span: Span, otherwise: DescribedMiss,
    ) -> R<(RValue, Ty, Repr)> {
        self.described_member_read_impl(subject, of, prop, otherwise)
    }

    /// Whether a value of a type the box describes answers `prop` with a
    /// value of its own: a layout's field, a class's field or getter, a
    /// view's length and offsets, or a property the API table declares.
    pub(in crate::build) fn described_holds(&self, t: &Ty, prop: &str) -> bool {
        match t {
            Ty::Shape(_) => {
                self.a.member_has_field(t, prop)
                    || (prop == "constructor"
                        && self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some())
            }
            Ty::Dict(_) => {
                (prop == "constructor"
                    && self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some())
                    || crate::api::property_on(t, prop).is_some()
            }
            Ty::Class(c) => {
                self.a.member_has_field(t, prop)
                    || self.a.proto_slot(c, prop).is_some_and(|(owner, _)| {
                        self.static_globals.contains_key(&Analysis::proto_global(&owner, prop))
                    })
                    || self.a.classes.get(c).is_some_and(|ci| {
                        ci.getters.contains_key(prop)
                            || (ci.methods.contains_key(prop)
                                && !ci.abstract_members.iter().any(|s| matches!(s, crate::infer::VSlot::Method(n) if n == prop)))
                            || (prop == "constructor"
                                && self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some()
                                && self.has_unknown_ctor_class(t))
                    })
            }
            Ty::Fn(sig) => {
                crate::infer::class_constructed(sig).is_some_and(|class| {
                    match self.a.static_member(&class, prop) {
                        Some(
                            crate::infer::StaticMember::Field(..)
                            | crate::infer::StaticMember::Getter(..),
                        ) => true,
                        Some(crate::infer::StaticMember::Method(key)) => {
                            self.a.fns.get(&key).is_some_and(|s| s.receiver.is_none())
                        }
                        _ => false,
                    }
                }) || sig.properties.is_some_and(|shape| self.a.shapes[shape as usize].field(prop).is_some())
                    || matches!(prop, "name" | "length" | "prototype")
            }
            Ty::TypedArray(_) => {
                matches!(prop, "length" | "byteLength" | "byteOffset" | "buffer")
                    || crate::api::property_on(t, prop).is_some()
            }
            Ty::Array(_)
            | Ty::ArrayMin(..)
            | Ty::Tuple(_)
            | Ty::OpenTuple(_)
            | Ty::Str
            | Ty::StrLit(_)
            | Ty::StrSet(_) => {
                prop == "length" || crate::api::property_on(t, prop).is_some()
            }
            other => crate::api::property_on(other, prop).is_some(),
        }
    }

    pub(in crate::build) fn dispatch_members(
        &mut self, value: Operand, source: &Ty, result: Ty, repr: Repr, span: Span,
        mut operation: impl FnMut(&mut Self, Operand, Ty) -> R<(RValue, Ty, Repr)>,
    ) -> R<(RValue, Ty, Repr)> {
        let (selector, members) = if let Ty::Union(i) = source {
            let members: Vec<_> = self.a.union_arms(*i).iter().filter_map(|(_, layout, member)| {
                Some((self.a.member_ty(member), i64::from(self.a.layout_id(layout)?), None))
            }).collect();
            (RValue::UnionIndex(value.clone()), members)
        } else {
            let members = self.a.tagged_slots(source.inner()).unwrap_or_default().into_iter()
                .map(|(ty, slot, tag)| (ty, i64::from(tag), Some(slot))).collect();
            (RValue::SumTag(value.clone()), members)
        };
        if members.is_empty() {
            if matches!(source, Ty::Union(_)) {
                return Ok((RValue::Use(zero_of(&result, repr)), result, repr));
            }
            return err(self.file, span, format!("union dispatch has no members (source: {})", self.a.show(source)));
        }
        let selector = self.into_temp(selector, Ty::Num, Repr::Int);
        let out = (result != Ty::Void).then(|| self.temp(result.clone(), repr));
        let join = self.fresh();
        let default = self.fresh();
        let bodies: Vec<_> = members.into_iter().map(|(ty, tag, slot)| (self.fresh(), ty, tag, slot)).collect();
        let arms = bodies.iter().map(|(block, _, tag, _)| (Const::Int(*tag), *block)).collect();
        self.terminate(Term::Switch { scrutinee: selector, arms, default });
        for (block, member, _, slot) in bodies {
            self.start(block);
            let read = match slot {
                Some(slot) => RValue::SumGet { value: value.clone(), ty: member.clone(), slot },
                None => RValue::Use(value.clone()),
            };
            let receiver = self.into_temp(read, member.clone(), Repr::F64);
            let (rv, ty, from_repr) = operation(self, receiver, member)?;
            let (rv, _, _) = self.convert(rv, ty, from_repr, &result, repr);
            if let Some(out) = out {
                self.emit(StmtKind::Assign(Place::Local(out), rv));
            } else {
                self.emit(StmtKind::Eval(rv));
            }
            self.terminate(Term::Goto(join));
        }
        self.start(default);
        if let Some(out) = out {
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(zero_of(&result, repr))));
        }
        self.terminate(Term::Goto(join));
        self.start(join);
        let value = out.map_or_else(|| zero_of(&result, repr), |out| Operand::Copy(Place::Local(out)));
        Ok((RValue::Use(value), result, repr))
    }

    /// A constant of a namespace named by a key known as the program runs:
    /// the key compared against each name it may be, and `undefined` past
    /// them where it may be any string.
    fn namespace_index(&mut self, m: &'a ComputedMemberExpression<'a>, surface: &'static str, names: &[String], exhaustive: bool) -> R<(RValue, Ty, Repr)> {
        let node = m.node_id();
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        let (rv, kt, kr) = self.expr(&m.expression)?;
        let key = self.materialise(rv, kt, kr);
        let output = self.temp(ty.clone(), repr);
        let join = self.fresh();
        for name in names {
            let literal = self.intern(name);
            let test = self.rt_call("ts_str_eq", vec![key.clone(), Operand::Const(Const::Str(literal))], Ty::Bool, Repr::Int);
            let cond = self.into_temp(test, Ty::Bool, Repr::Int);
            let (found, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond, then: found, else_: next });
            self.start(found);
            let (rv, got, r) = self.module_property(crate::loader::Dep::Builtin(surface), name, m.span, node)?;
            let (rv, _, _) = self.convert(rv, got, r, &ty, repr);
            self.emit(StmtKind::Assign(Place::Local(output), rv));
            self.terminate(Term::Goto(join));
            self.start(next);
        }
        if exhaustive {
            let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(invalid));
            self.terminate(Term::Unreachable);
        } else {
            let (rv, _, _) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr);
            self.emit(StmtKind::Assign(Place::Local(output), rv));
            self.terminate(Term::Goto(join));
        }
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(output))), ty, repr))
    }

    /// A record's key as the string it is looked up under. A number names the
    /// property its digits spell, as it does in node: `byLen[2]` and
    /// `byLen["2"]` are one entry.
    pub(in crate::build) fn record_key(&mut self, index: &'a Expression<'a>) -> R<Operand> {
        let (rv, ty, repr) = self.expr(index)?;
        if ty.inner().is_num() || ty.is_opt() || matches!(ty.inner(), Ty::Unknown | Ty::Any | Ty::Sum(_)) {
            let value = self.materialise(rv, ty.clone(), repr);
            return self.to_string_op(value, &ty, repr, index.span());
        }
        let (rv, ty, repr) = self.convert(rv, ty, repr, &Ty::Str, Repr::F64);
        Ok(self.materialise(rv, ty, repr))
    }

    /// What a member of a sum answers for a read of `name`, where that is
    /// written down: a field, a getter, or a property the table declares at a
    /// type of its own. `size` is a `number` on a `Stats` and a `bigint` on a
    /// `BigIntStats`, exactly as it may be on two classes. A table property
    /// whose type a rule works out says nothing here.
    fn field_ty(&self, base: &Ty, name: &str) -> Option<Ty> {
        match base.inner() {
            Ty::Shape(_) | Ty::Class(_) => self.a.data_member(base, name),
            builtin => crate::api::property_on(builtin, name)
                .filter(|m| !m.return_inferred && m.ret_from.is_none())
                .map(|m| (m.ret)(builtin)),
        }
    }

    fn ruled_out(&self, got: &Ty, want: &Ty) -> bool {
        match want {
            Ty::Sum(u) => self.a.sums[*u as usize].members.iter().all(|m| self.ruled_out(got, m)),
            Ty::Opt(inner, _) => !matches!(got, Ty::Null | Ty::Undef | Ty::Void) && self.ruled_out(got, inner),
            _ => matches!(
                (crate::ty::value_kind(got), crate::ty::value_kind(want)),
                (Some(g), Some(w)) if g != w
            ),
        }
    }

    /// `a?.b.c` stops at the first nullish link and yields undefined for the
    /// whole chain, rather than for that one step. The bail block is shared by
    /// every link, so a chain of any length is one branch per link and one
    /// join at the end.
    pub(in crate::build) fn chain(&mut self, c: &'a ChainExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = c.node_id();
        let raw_ty = self.node_ty(node);
        let raw_repr = self.node_repr(node);
        // An optional chain's base may be nullish at runtime even when typed
        // non-optional (`declare` / `!` fields read before assignment, e.g.
        // `this.cache?.scheduler`, or `.mjs` with `strictNullChecks: false`);
        // widen non-nullish result types so the bail branch represents
        // `undefined` cleanly without storing `null` into a primitive slot.
        let ty = if !matches!(
                raw_ty,
                Ty::Any | Ty::Unknown | Ty::Undef | Ty::Void | Ty::Never | Ty::Opt(..)
            )
            && !self.a.tagged_members(&raw_ty).is_some_and(|m| m.contains(&Ty::Undef))
        {
            raw_ty.opt_with(crate::ty::Nullish::UNDEF)
        } else {
            raw_ty
        };
        let repr = if ty.is_opt() { Repr::F64 } else { raw_repr };

        let out = self.temp(ty.clone(), repr);
        let bail = self.fresh();
        let join = self.fresh();

        let inner = self.chain_element(&c.expression, bail)?;
        let (irv, ity, ir) = inner;
        let (conv, _, _) = self.convert(irv, ity, ir, &ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), conv));
        self.terminate(Term::Goto(join));

        self.start(bail);
        if ty != Ty::Void {
            let (undef_rv, _, _) = self.convert(
                RValue::Use(Operand::Const(Const::Undef)),
                Ty::Undef,
                Repr::F64,
                &ty,
                repr,
            );
            self.emit(StmtKind::Assign(Place::Local(out), undef_rv));
        }
        self.terminate(Term::Goto(join));

        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    fn chain_element(
        &mut self,
        e: &'a ChainElement<'a>,
        bail: BlockId,
    ) -> R<(RValue, Ty, Repr)> {
        match e {
            ChainElement::StaticMemberExpression(m) => {
                let receiver = self.property_receiver(&m.object, m.node_id());
                if !m.optional && !Self::has_optional_link(&m.object) {
                    let want = self.node_ty(m.node_id());
                    let wr = self.node_repr(m.node_id());
                    if let Some(read) = self.member_through_narrowed_union_prop(
                        receiver,
                        m.property.name.as_str(),
                        None,
                        m.node_id(),
                        (&want, wr),
                        m.span,
                    )? {
                        return Ok(read);
                    }
                }
                let base = self.chain_base(receiver, m.optional, bail)?;
                self.member_on(base, m.property.name.as_str(), m.node_id(), m.span)
            }
            ChainElement::ComputedMemberExpression(m) => {
                if let Some(got) = self.global_const_slot_read(m)? {
                    return Ok(got);
                }
                let base = self.chain_base(self.property_receiver(&m.object, m.node_id()), m.optional, bail)?;
                self.index_on(base, &m.expression, m.node_id(), m.span)
            }
            ChainElement::CallExpression(call) => self.chain_call(call, bail),
            other => err(self.file, other.span(), "this optional chain is not supported yet in the MIR builder"),
        }
    }

    /// A call that is a link of a chain: its callee is tested where it is
    /// optional, and every link in front of it jumps to the chain's one bail
    /// block rather than answering `undefined` for itself.
    fn chain_call(
        &mut self,
        call: &'a CallExpression<'a>,
        bail: BlockId,
    ) -> R<(RValue, Ty, Repr)> {
        if call.optional
            && let Expression::StaticMemberExpression(m) = &call.callee
            && let Some(as_ns) = self.global_name(&m.object)
            && matches!(as_ns.as_str(), "globalThis" | "global")
            && crate::api::find("globalThis", m.property.name.as_str()).is_none()
            && self.node_ty(call.node_id()) == Ty::Undef
        {
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64));
        }
        if let Expression::StaticMemberExpression(m) = &call.callee {
            let base = self.chain_base(self.property_receiver(&m.object, m.node_id()), m.optional, bail)?;
            // `o.m?.()` puts the link on the property rather than on
            // the object in front of it, so what is tested is the
            // function the field holds and not `o`.
            if call.optional
                && let Some(r) = self.optional_field_call(&base, m, call, bail)?
            {
                return Ok(r);
            }
            let node = call.node_id();
            let ty = self.node_ty(node);
            let repr = self.node_repr(node);
            // A module held as a value: the call is the module's own.
            if let Some(dep) = self.module_of(&m.object).or(match base.1.inner() {
                Ty::Module(dep) => Some(*dep),
                _ => None,
            }) {
                return self.module_call(dep, m.property.name.as_str(), call, ty, repr);
            }
            return self.method_on(base, m.property.name.as_str(), call, ty, repr, m.span);
        }
        // `f?.(x)`, where the callee is the optional link rather than
        // an object in front of it. The value is tested and the call
        // is on the branch where it is there.
        if call.optional {
            let (callee, cty, _) = self.chain_base(&call.callee, true, bail)?;
            if self.fn_sum(&cty).is_some() {
                return self.fn_sum_call(call, callee, &cty);
            }
            let Ty::Fn(f) = cty.inner().clone() else {
                return err(self.file, call.span, format!("`{cty}` is not callable"));
            };
            let (args, count) = self.closure_args(call, &f)?;
            let Some(place) = callee.place().cloned() else {
                return err(self.file, call.span, "this call form is not supported yet in the MIR builder");
            };
            let rv = self.closure_call_n(
                Callee::Closure(Operand::Copy(place)),
                args,
                count,
                f.ret.clone(),
                Repr::F64,
            );
            return Ok((rv, f.ret.clone(), Repr::F64));
        }
        self.call(call)
    }

    /// Whether a link, or any link in front of it, is written with `?.`, which
    /// is what makes it part of the chain's short-circuit rather than an
    /// ordinary expression the chain begins from.
    fn has_optional_link(e: &Expression<'_>) -> bool {
        match e {
            Expression::StaticMemberExpression(m) => m.optional || Self::has_optional_link(&m.object),
            Expression::ComputedMemberExpression(m) => m.optional || Self::has_optional_link(&m.object),
            Expression::CallExpression(c) => c.optional || Self::has_optional_link(&c.callee),
            _ => false,
        }
    }

    /// `o.m?.()`, where the property holds a function that may be absent.
    ///
    /// Answers `None` where the property is not an optional function, which is
    /// every other shape of optional call and leaves them to the paths that
    /// already handle them.
    fn optional_field_call(
        &mut self,
        base: &(Operand, Ty, Repr),
        m: &'a StaticMemberExpression<'a>,
        call: &'a CallExpression<'a>,
        bail: BlockId,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let (recv, bty, _) = base;
        let prop = m.property.name.as_str();
        if let Ty::Iface(i) = bty.inner() {
            return self.optional_witness_call(recv.clone(), *i, prop, call, bail);
        }
        let Some((value, fty, repr)) = self.named_field_value(recv, bty, prop, m.span)? else { return Ok(None) };
        if !fty.is_opt() || !matches!(fty.inner(), Ty::Fn(_)) {
            return Ok(None);
        }
        let held = self.materialise(value, fty.clone(), repr);
        let nullish = self.is_nullish(held.clone(), &fty);
        let present = self.fresh();
        self.terminate(Term::If { cond: nullish, then: bail, else_: present });
        self.start(present);
        let Ty::Fn(f) = fty.inner().clone() else {
            return err(self.file, m.span, "an optional call needs a function");
        };
        let (mut args, count) = self.closure_args(call, &f)?;
        self.with_receiver(&mut args, &f, recv.clone(), bty);
        let rv = self.closure_call_n(Callee::Closure(held), args, count, f.ret.clone(), Repr::F64);
        Ok(Some((rv, f.ret.clone(), Repr::F64)))
    }

    /// `s.flush?.()`, where `s` is a witness and `flush` an optional method.
    ///
    /// A witness keeps its methods in a table rather than at an offset in the
    /// value it carries, so an absent member is a null in the slot and the
    /// test is on what the slot holds. What is in it is the method already
    /// bound to the value rather than a closure, so the call is the ordinary
    /// `Callee::Bound`; the read below only decides whether to make it.
    fn optional_witness_call(
        &mut self,
        recv: Operand,
        shape: u32,
        prop: &str,
        call: &'a CallExpression<'a>,
        bail: BlockId,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let Some((slot, fty)) = self
            .a
            .shapes
            .get(shape as usize)
            .and_then(|sh| sh.field(prop).map(|(k, f)| (k as u32, f.ty.clone())))
        else {
            return Ok(None);
        };
        if !fty.is_opt() || !matches!(fty.inner(), Ty::Fn(_)) {
            return Ok(None);
        }
        // Nothing counts a table entry: the table is a module constant and the
        // entry a bare function pointer. `Ty::Undef` is what this builder
        // already calls an opaque pointer, and holding it as one keeps the
        // reference-counting walk from taking a reference to something there
        // is no reference to.
        let here = self.view_member_present(recv.clone(), shape, prop);
        let present = self.fresh();
        self.terminate(Term::If { cond: here, then: present, else_: bail });
        self.start(present);
        let Ty::Fn(f) = fty.inner().clone() else { unreachable!("just matched") };
        let (mut args, count) = self.closure_args(call, &f)?;
        if f.this_param.is_some() {
            args.remove(0);
        }
        let rv =
            self.closure_call_n(
                Callee::Bound { witness: recv, view: shape, slot },
                args,
                count,
                f.ret.clone(),
                Repr::F64,
            );
        Ok(Some((rv, f.ret.clone(), Repr::F64)))
    }

    /// Evaluate the object a link is applied to, jumping to `bail` when the
    /// link is optional and the object is nullish.
    pub(in crate::build) fn chain_base(
        &mut self,
        object: &'a Expression<'a>,
        optional: bool,
        bail: BlockId,
    ) -> R<(Operand, Ty, Repr)> {
        let (rv, ty, repr) = match object {
            Expression::ChainExpression(c) => self.chain_element(&c.expression, bail)?,
            // A link in the middle of the same chain. There is one
            // `ChainExpression` around the whole of `a?.b?.c`, so every link
            // but the outermost is an ordinary member expression carrying its
            // own `?.`, and lowering one through `expr` read it without
            // testing what it was read from: `a?.b?.c` with `a` absent walked
            // a null pointer.
            // A member of a module namespace is not a link: `process` is a
            // surface rather than a value, so there is nothing in front of
            // `process.stdout` to test. Reading it through `chain_base` asked
            // for `process` itself and was told there is no such value.
            Expression::StaticMemberExpression(m)
                if self.module_of(&m.object).is_some()
                    || self.namespace_of(&m.object).is_some()
                    || self.global_module_read(m)
                    || crate::loader::global_object(&m.object).is_some() =>
            {
                self.expr(object)?
            }
            Expression::StaticMemberExpression(m) => {
                let receiver = self.property_receiver(&m.object, m.node_id());
                let narrowed = if !m.optional && !Self::has_optional_link(&m.object) {
                    let want = self.node_ty(m.node_id());
                    let wr = self.node_repr(m.node_id());
                    self.member_through_narrowed_union_prop(
                        receiver,
                        m.property.name.as_str(),
                        None,
                        m.node_id(),
                        (&want, wr),
                        m.span,
                    )?
                } else {
                    None
                };
                if let Some(read) = narrowed {
                    read
                } else {
                    let base = self.chain_base(receiver, m.optional, bail)?;
                    self.member_on(base, m.property.name.as_str(), m.node_id(), m.span)?
                }
            }
            Expression::ComputedMemberExpression(m) => {
                if let Some(got) = self.global_const_slot_read(m)? {
                    got
                } else {
                    let base = self.chain_base(self.property_receiver(&m.object, m.node_id()), m.optional, bail)?;
                    self.index_on(base, &m.expression, m.node_id(), m.span)?
                }
            }
            // A call in the middle of the chain, `s?.split(",")[0]`, whose own
            // links stop the whole chain rather than answering `undefined`
            // for the call.
            Expression::CallExpression(call) if Self::has_optional_link(object) => {
                self.chain_call(call, bail)?
            }
            // `(u as T)?.x` with `u` absent: node reads nothing off it, so
            // the absence leaves the chain before the assertion asks.
            Expression::ParenthesizedExpression(p) if optional && matches!(p.expression.without_parentheses(), Expression::TSAsExpression(_)) => {
                let inner = p.expression.without_parentheses();
                let Expression::TSAsExpression(t) = inner else { unreachable!("matched above") };
                self.assertion(inner, t, Some(bail))?
            }
            other => self.expr(other)?,
        };
        let o = self.materialise(rv, ty.clone(), repr);
        if !optional {
            return Ok((o, ty, repr));
        }
        let nullish = self.is_nullish(o.clone(), &ty);
        let present = self.fresh();
        self.terminate(Term::If { cond: nullish, then: bail, else_: present });
        self.start(present);
        // Past the test the value cannot be nullish, so the rest of the chain
        // sees the narrowed type.
        Ok((o, ty.inner().clone(), repr))
    }

    /// `globalThis.process`, a module held as a value.
    fn global_module_read(&self, m: &StaticMemberExpression<'a>) -> bool {
        matches!(&m.object, Expression::Identifier(g) if g.name == "globalThis" && self.sym_of_ref(g).is_none())
            && crate::infer::global_module(m.property.name.as_str()).is_some()
    }

    pub(in crate::build) fn static_member(&mut self, m: &'a StaticMemberExpression<'a>) -> R<(RValue, Ty, Repr)> {
        // One per module, so the word carries nothing and what reads it
        // reads the type.
        if self.global_module_read(m)
            && matches!(self.node_ty(m.node_id()).inner(), Ty::Module(_))
            && let Some(module) = crate::infer::global_module(m.property.name.as_str())
        {
            return Ok(self.module_word(Dep::Builtin(module)));
        }
        if matches!(&m.object, Expression::Identifier(g) if g.name == "globalThis" && self.sym_of_ref(g).is_none())
            && self.node_ty(m.node_id()) == Ty::Undef
        {
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64));
        }
        // A worklet node's or processor's `port`, which the library declares
        // once for every node and the checker typed by the processor's name.
        // The value is the same pointer either way.
        if let Some(t) = self.a.worklet_port_types.get(&m.node_id()).cloned() {
            let (rv, _, repr) = self.static_member_read(m)?;
            return Ok((rv, t, repr));
        }
        self.static_member_read(m)
    }

    /// `(x as Sub).f` over an `x` of a base class, where `f` is a field.
    ///
    /// Node never tests an `as`: it reads `f` off whatever object is there.
    /// `(constraint as PrefixUnaryExpression).operator` over a
    /// `TypeOperatorNode` is the shape, two classes under one base that each
    /// declare an `operator`, and the read is that object's own. So the field
    /// is read from whichever class the object is, among those that declare
    /// it with the type the read wants, and only an object with no such field
    /// is refused, where node would answer `undefined`.
    fn field_through_downcast(&mut self, m: &'a StaticMemberExpression<'a>) -> R<Option<(RValue, Ty, Repr)>> {
        let Expression::TSAsExpression(cast) = m.object.without_parentheses() else { return Ok(None) };
        let got = self.node_ty(cast.expression.node_id());
        let want = self.node_ty(cast.node_id());
        let Ty::Class(sub) = want.inner().clone() else { return Ok(None) };
        if got.is_opt() || want.is_opt() {
            return Ok(None);
        }
        let Some(base) = crate::infer::Infer::downcast_base(self.a, &got, &want) else { return Ok(None) };
        if !self.a.classes.contains_key(&base) {
            return Ok(None);
        }
        let prop = m.property.name.as_str();
        let Some((_, field)) = self.a.classes.get(&sub).and_then(|ci| ci.field(prop)).map(|(i, f)| (i, f.clone())) else {
            return Ok(None);
        };
        let ty = self.node_ty(m.node_id());
        let repr = self.node_repr(m.node_id());
        let (rv, gt, gr) = self.expr(&cast.expression)?;
        let value = self.materialise(rv, gt, gr);
        let Some(local) = value.local() else { return Ok(None) };
        // Declared where the base already has it: the read is the base's, and
        // the cast changed nothing about it.
        if self.a.classes.get(&base).is_some_and(|bi| bi.field(prop).is_some()) {
            let (place, ft, fr) = self.field_place(local, &got, prop, m.span)?;
            return Ok(Some(self.convert(RValue::Load(place), ft, fr, &ty, repr)));
        }
        // Every class that declares it, made or not: an abstract one is made
        // through its subclasses, which the instance test below covers.
        let roots: Vec<String> = crate::infer::Infer::field_roots(self.a, &base, prop, false)
            .into_iter()
            .filter(|r| {
                self.a.classes.get(r).and_then(|ci| ci.field(prop)).is_some_and(|(_, f)| f.ty == field.ty)
            })
            .collect();
        let out = self.temp(ty.clone(), repr);
        let done = self.fresh();
        for root in &roots {
            let is = self.into_temp(
                RValue::IsInstance { value: value.clone(), base: base.clone(), class: root.clone() },
                Ty::Bool,
                Repr::Int,
            );
            let (hit, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is, then: hit, else_: next });
            self.start(hit);
            let held = self.into_temp(RValue::Use(value.clone()), Ty::Class(root.clone()), Repr::F64);
            let Some(held) = held.local() else { return Ok(None) };
            let (place, ft, fr) = self.field_place(held, &Ty::Class(root.clone()), prop, m.span)?;
            let (rv, _, _) = self.convert(RValue::Load(place), ft, fr, &ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(done));
            self.start(next);
        }
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        self.start(done);
        Ok(Some((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr)))
    }

    /// Direct property read through `(x as { k?: T }).k` or `(x as { k?: T })[k]`:
    /// when `x` is `unknown`, `any`, a view (`Ty::Iface`), or an object-only sum
    /// (such as `object`), and every field of the asserted concrete shape is
    /// optional, read `prop` directly off `x` and narrow only that field instead
    /// of materialising a throwaway copy of the whole shape via `ts.unknown.layout.*`.
    fn member_through_shape_assertion(
        &mut self,
        obj_expr: &'a Expression<'a>,
        prop: &str,
        index_expr: Option<&'a Expression<'a>>,
        want: &Ty,
        wr: Repr,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let Some(raw) = self.member_through_shape_assertion_raw(obj_expr, prop, index_expr)? else {
            return Ok(None);
        };
        let Some(narrow_target) = raw.narrow_target else {
            return Ok(Some((raw.rv, raw.ty, raw.repr)));
        };
        let (narrow_rv, narrow_ty, narrow_r) =
            self.checked_narrow(raw.rv, raw.ty, raw.repr, &narrow_target)?;
        Ok(Some(self.convert(narrow_rv, narrow_ty, narrow_r, want, wr)))
    }

    /// Raw property read through `(x as ShapeOrIface).k` or `(x as ShapeOrIface)[k]`.
    ///
    /// Returns the raw property read before `checked_narrow` so callers that
    /// only probe truthiness or read into `unknown` / `any` can use it directly
    /// without trapping on an absent or differently typed field.
    pub(in crate::build) fn member_through_shape_assertion_raw(
        &mut self,
        obj_expr: &'a Expression<'a>,
        prop: &str,
        index_expr: Option<&'a Expression<'a>>,
    ) -> R<Option<RawAssertedMember>> {
        let Expression::TSAsExpression(cast) = obj_expr.without_parentheses() else {
            return Ok(None);
        };
        if matches!(cast.expression.without_parentheses(), Expression::TSAsExpression(_))
            || self.a.implied_narrow.contains_key(&(self.scope, cast.node_id()))
            || self.a.implied_narrow.contains_key(&(self.scope, cast.expression.node_id()))
            || self.a.implied_narrow.contains_key(&(self.scope, obj_expr.node_id()))
        {
            return Ok(None);
        }
        let (shape, is_iface_cast) = match self.node_ty(cast.node_id()) {
            Ty::Shape(shape) => (shape, false),
            Ty::Iface(shape) => (shape, true),
            _ => return Ok(None),
        };
        let Some(sh) = self.a.shapes.get(shape as usize) else {
            return Ok(None);
        };
        if (!is_iface_cast && sh.iface)
            || sh.index_value.is_some()
            || sh.accessor(true, prop).is_some()
            || (!is_iface_cast && !sh.fields.iter().all(|f| f.optional || f.ty.is_opt()))
        {
            return Ok(None);
        }
        let Some((_, field)) = sh.field(prop) else {
            return Ok(None);
        };
        if is_iface_cast && matches!(field.ty.inner(), Ty::Fn(_)) {
            return Ok(None);
        }
        let field_ty = field.ty.clone();
        let field_optional = field.optional;
        let got = self.node_ty(cast.expression.node_id());
        if got.is_opt() {
            return Ok(None);
        }
        let is_iface = matches!(got, Ty::Iface(_));
        let is_unknown = matches!(got, Ty::Unknown | Ty::Any);
        if is_iface_cast && is_unknown {
            return Ok(None);
        }
        let is_object_sum = matches!(got, Ty::Sum(u) if {
            let members = &self.a.sums[u as usize].members;
            !members.is_empty()
                && members.iter().all(|m| {
                    *m == Ty::Described
                        || (!m.is_opt()
                            && m.is_ptr()
                            && !matches!(
                                m,
                                Ty::Str
                                    | Ty::StrLit(_)
                                    | Ty::StrSet(_)
                                    | Ty::BigInt
                                    | Ty::Symbol
                                    | Ty::UniqueSym(_)
                                    | Ty::Null
                                    | Ty::Undef
                                    | Ty::Never
                                    | Ty::Unknown
                                    | Ty::Any
                                    | Ty::Module(_)
                            ))
                })
        });
        if !is_iface && !is_unknown && !is_object_sum {
            return Ok(None);
        }
        let use_view_get = is_iface && !prop.starts_with("@@");
        if !use_view_get {
            if !is_unknown && !self.can_widen_to_unknown(&got) {
                return Ok(None);
            }
            let any_hidden_described_holder = self
                .a
                .described
                .iter()
                .chain(self.fresh_descs.iter())
                .any(|t| match t {
                    Ty::Shape(s) => {
                        let s_sh = &self.a.shapes[*s as usize];
                        s_sh.accessor(true, prop).is_some()
                            || self.a.widened.get(s).is_some_and(|wider| {
                                wider.iter().any(|&w| {
                                    self.a.shapes.get(w as usize).is_some_and(|wsh| {
                                        wsh.accessor(true, prop).is_some()
                                            || (wsh.field(prop).is_some()
                                                && s_sh.field(prop).is_none())
                                    })
                                })
                            })
                    }
                    _ => false,
                });
            if any_hidden_described_holder {
                return Ok(None);
            }
        }
        let (orv, ot, or_) = self.expr(&cast.expression)?;
        if *ot.inner() == Ty::Never {
            return Ok(Some(RawAssertedMember {
                rv: RValue::Use(Operand::Const(Const::Undef)),
                ty: Ty::Never,
                repr: Repr::F64,
                narrow_target: None,
            }));
        }
        let o = self.materialise(orv, ot.clone(), or_);
        let o = if let Some(idx) = index_expr {
            let impure = self.rest_impure(std::iter::once(Some(idx)));
            let o = self.snapshot(o, &ot, or_, impure);
            let (krv, kt, kr) = self.expr(idx)?;
            let _ = self.materialise(krv, kt, kr);
            o
        } else {
            o
        };
        let (read_rv, read_ty, read_r) = if use_view_get
            && let Ty::Iface(view) = &ot
        {
            self.view_property_get(o, *view, prop)
        } else {
            let unk = if matches!(ot, Ty::Unknown | Ty::Any) {
                o
            } else {
                let (urv, ut, ur) =
                    self.convert(RValue::Use(o), ot.clone(), or_, &Ty::Unknown, Repr::F64);
                self.materialise(urv, ut, ur)
            };
            if matches!(ot.inner(), Ty::Unknown | Ty::Any) || ot.is_opt() {
                self.require_property_receiver(unk.clone());
            }
            self.described_member_read_impl(&unk, &Ty::Unknown, prop, DescribedMiss::Runtime)?
        };
        let narrow_target = if field_optional
            && !field_ty.is_opt()
            && !matches!(field_ty, Ty::Unknown | Ty::Any | Ty::Undef)
        {
            field_ty.opt()
        } else {
            field_ty
        };
        Ok(Some(RawAssertedMember {
            rv: read_rv,
            ty: read_ty,
            repr: read_r,
            narrow_target: Some(narrow_target),
        }))
    }

    fn static_member_read(&mut self, m: &'a StaticMemberExpression<'a>) -> R<(RValue, Ty, Repr)> {
        let node = m.node_id();
        let _ty = self.node_ty(node);
        let _repr = self.node_repr(node);
        let prop = m.property.name.as_str();
        // `arguments.length` on a lazily-materialized `arguments`: read the
        // argument count directly without allocating or populating the array.
        if prop == "length"
            && let Expression::Identifier(id) = m.object.without_parentheses()
            && id.name == "arguments"
            && self.lazy_arguments.is_some()
        {
            let rv = self.lazy_arguments_length()?;
            return Ok(self.convert(rv, Ty::Num, Repr::Int, &_ty, _repr));
        }
        // `x.constructor.name`: answer the runtime class name directly instead
        // of materialising a callable constructor closure for every subclass.
        if prop == "name"
            && let Expression::StaticMemberExpression(inner) = m.object.without_parentheses()
            && !inner.optional
            && inner.property.name == "constructor"
            && matches!(self.node_ty(inner.node_id()).inner(), Ty::Fn(_))
        {
            let recv_ty = if matches!(inner.object.without_parentheses(), Expression::ThisExpression(_)) {
                self.body.self_class.clone().map(Ty::Class)
            } else {
                Some(self.node_ty(inner.object.node_id()))
            };
            if let Some(Ty::Class(class)) = recv_ty
                && self.a.classes.contains_key(&class)
                && crate::infer::Infer::native_of(self.a, &class).is_none()
                && !self
                    .a
                    .data_member(&Ty::Class(class.clone()), "constructor")
                    .is_some_and(|declared| matches!(declared.inner(), Ty::Fn(_)))
                && self.a.class_values(&class).iter().all(|k| {
                    !self.a.class_closures.contains_key(k)
                        && self.a.classes.get(k).is_none_or(|ci| {
                            ci.statics.iter().all(|f| f.name != "name")
                                && !ci.static_getters.contains_key("name")
                        })
                })
            {
                let (rv, ot, or) = self.expr(&inner.object)?;
                let object = self.materialise(rv, ot, or);
                return Ok(self.constructor_name_of(object, &class, &_ty, _repr));
            }
        }
        if let Some(read) = self.field_through_downcast(m)? {
            return Ok(read);
        }
        // `globalThis.x`, which reads the same slot the bare name does.
        if let Some(g) = self.ext_global_slot(&m.object, prop) {
            return Ok((RValue::Load(Place::Global(g.slot)), g.ty, g.repr));
        }
        if let Some(read) = self.global_object_member(&m.object, prop, node, m.span)? {
            return Ok(read);
        }
        // `super.v` is the base's accessor called on this instance. It never
        // goes through the vtable, which is the whole point of writing it:
        // `super` names the implementation one level up.
        if matches!(&m.object, Expression::Super(_)) {
            if self.detached {
                return Err(Self::detached_refusal(self.file, m.span, "`super`"));
            }
            let Some(cls) = self.body.self_class.clone() else {
                return err(self.file, m.span, "`super` outside a class");
            };
            let Some(base) = self.a.classes.get(&cls).and_then(|i| i.base.clone()) else {
                return err(self.file, m.span, format!("`{cls}` has no base class"));
            };
            let Some(g) = self.a.classes[&base].getters.get(prop).cloned() else {
                return err(self.file, m.span, format!("`{base}` has no getter `{prop}`"));
            };
            let Some(this) = self.this_local else {
                return err(self.file, m.span, "`super` outside a method");
            };
            let recv = Operand::Copy(Place::Local(this));
            let rv = self.user_call(g.ll_name.clone(), vec![recv], g.ret.clone(), g.ret_repr);
            let want = self.node_ty(node);
            let wr = self.node_repr(node);
            return Ok(self.convert(rv, g.ret, g.ret_repr, &want, wr));
        }
        if let Some(e) = self.enum_value(&m.object) {
            let Some(v) = self.a.enums[&e].value(prop).cloned() else {
                return err(self.file, m.span, format!("`{e}` has no member `{prop}`"));
            };
            let (rv, t, r) = self.enum_const(&v);
            let node = m.node_id();
            let want = self.node_ty(node);
            let wr = self.node_repr(node);
            return Ok(self.convert(rv, t, r, &want, wr));
        }
        if let Some(c) = self.class_value(&m.object) {
            let named = super::statics::Statics::Named(c.clone());
            if let Some(read) = self.static_get(&named, prop, None, m.span)? {
                return Ok(read);
            }
            if let Some(read) = self.class_constant(&c, prop) {
                return Ok(read);
            }
            if let Some(member) = crate::api::find(&c, prop).filter(|m| m.has_value()) {
                return self.api_as_value(member, m.span);
            }
            if self.a.static_member(&c, prop).is_some() {
                let (crv, cty, crepr) = self.constructor_value(&c, m.span)?;
                let ctor = self.materialise(crv, cty, crepr);
                let want = self.node_ty(node);
                let wr = self.node_repr(node);
                return self.function_property_read(ctor, prop, &want, wr);
            }
            return err(self.file, m.span, format!("`{c}` has no static `{prop}`"));
        }
        if matches!(&m.object, Expression::ImportMeta(_)) {
            let Some(text) = self.graph.unit(self.file).meta(prop) else {
                return err(self.file, m.span, format!("`import.meta.{prop}` is not supported"));
            };
            // The entry file is the executable, as node's single executable
            // application has it: `realpathSync(process.argv[1]) ===
            // import.meta.filename` holds of the program that was run. What
            // the loader resolved against the source, an import or a worker's
            // URL, was settled while compiling and is not read here.
            if self.file == self.graph.entry && !self.resolves_beside(m.node_id()) {
                let path = self.rt_call("ts_exec_path", vec![], Ty::Str, Repr::F64);
                let path = self.into_temp(path, Ty::Str, Repr::F64);
                let rv = match prop {
                    "filename" => RValue::Use(path),
                    "dirname" => self.rt_call("ts_path_dirname", vec![path], Ty::Str, Repr::F64),
                    _ => {
                        let url = self.rt_call("ts_path_to_file_url", vec![path], Ty::Url, Repr::F64);
                        let url = self.into_temp(url, Ty::Url, Repr::F64);
                        self.rt_call("ts_url_href", vec![url], Ty::Str, Repr::F64)
                    }
                };
                return Ok((rv, Ty::Str, Repr::F64));
            }
            let i = self.intern(&text);
            return Ok((RValue::Use(Operand::Const(Const::Str(i))), Ty::Str, Repr::F64));
        }
        if self.a.cjs_units.contains(&self.file)
            && let Expression::Identifier(id) = m.object.without_parentheses()
            && self.sym_of_ref(id).is_none()
        {
            if id.name == "module" && prop == "exports" {
                return Ok((RValue::Use(Operand::Const(Const::Bool(true))), Ty::Bool, Repr::Int));
            }
            if id.name == "exports" {
                let (rv, t, r) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &Ty::Any, Repr::F64);
                return Ok((rv, t, r));
            }
        }
        if let Some(module) = self.module_of(&m.object) {
            return self.module_property(module, prop, m.span, m.node_id());
        }
        if self.global_name(&m.object).is_none() && let Some(ns) = self.namespace_of(&m.object) {
            return self.module_property(Dep::Builtin(ns), prop, m.span, m.node_id());
        }
        // A class's constructor as a value: its static, which is the
        // class's own variable where no class below declares it again and
        // otherwise whichever the value's class has. An optional member the
        // class has none of reads `undefined`, and its name, length and
        // prototype are the function's own, read off the value below.
        if let Some(Ty::Fn(sig)) = self.node_ty_opt(m.object.node_id()).map(|t| t.inner().clone())
            && let Some(class) = crate::infer::class_constructed(&sig)
            && (self.a.static_member(&class, prop).is_some() || !matches!(prop, "name" | "length" | "prototype"))
        {
            if self.a.static_member(&class, prop).is_some()
                && let Some(of) = self.statics_of(&m.object)?
            {
                let want = (self.node_ty(node), self.node_repr(node));
                if let Some(read) = self.static_get(&of, prop, Some(want), m.span)? {
                    return Ok(read);
                }
            }
            let ty = self.node_ty(node);
            let repr = self.node_repr(node);
            // The checker's own question: whether the member can be held
            // where a function keeps its properties, or is an optional one
            // that never could be and so reads `undefined`.
            let boxed = sig.properties.is_some_and(|p| {
                self.a.shapes[p as usize].field(prop).is_some_and(|(_, f)| {
                    let boxed = std::cell::RefCell::default();
                    let assuming = std::cell::RefCell::default();
                    let widened = std::cell::RefCell::default();
                    let viewed = std::cell::RefCell::default();
                    let relation = crate::relation::TypeRelation {
                        a: self.a, boxed: &boxed, assuming: &assuming, widened: &widened, viewed: &viewed,
                        no_views: false, type_level: false, js_erased: true,
                    };
                    relation.compatible(&f.ty, &Ty::Unknown) || !f.ty.is_opt()
                })
            });
            if !boxed {
                let (orv, ot, or_) = self.expr(&m.object)?;
                let _ = self.materialise(orv, ot, or_);
                return Ok(self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr));
            }
        }
        // `d.name` on a record is `d["name"]`: the key is written rather than
        // computed, and nothing else about the lookup differs.
        {
            let obj_ty = self.node_ty_opt(m.object.node_id()).map(|t| t.inner().clone());
            // Not the record's `constructor`, which is no key of its own: it
            // is read with every other object's, in `member_on`.
            let made_by = prop == "constructor"
                && matches!(self.node_ty(node).inner(), Ty::Fn(_))
                && !matches!(&obj_ty, Some(Ty::Dict(v)) if matches!(v.inner(), Ty::Fn(_)));
            if let Some(Ty::Dict(v)) = obj_ty
                && !made_by
            {
                let (orv, ot, or_) = self.expr(&m.object)?;
                let d = self.materialise(orv, ot, or_);
                let i = self.intern(prop);
                let ty = self.node_ty(node);
                let repr = self.node_repr(node);
                let want = (*v).clone().opt();
                let got = self.dict_get(d, Operand::Const(Const::Str(i)), &v, want.clone(), Repr::F64);
                return Ok(self.dict_read_as(got, &v, want, &ty, repr));
            }
        }
        // A property on a surface the table names, which is what
        // `Int32Array.BYTES_PER_ELEMENT` is. Reached through the same path a
        // module's property is, because a static surface and a module differ
        // only in whether a program may import one.
        if let Some(surface) = self.prototype_surface_of(&m.object)
            && let Some(member) = crate::api::find(surface, prop).filter(|m| m.has_value())
        {
            return self.api_as_value(member, m.span);
        }
        if let Some(global) = self.global_name(&m.object)
            && let Some(member) = crate::api::find(&global, prop).filter(|m| m.has_value())
        {
            return self.api_as_value(member, m.span);
        }
        if let Some(global) = self.global_name(&m.object)
            && crate::api::property(&global, prop).is_some()
            && let Some(surface) = crate::api::surface_name(&global)
        {
            return self.module_property(Dep::Builtin(surface), prop, m.span, m.node_id());
        }
        if prop == "prototype"
            && let Some(global) = self.global_name(&m.object)
            && let Some(surface) = crate::api::surface_name(&format!("{global}.prototype"))
        {
            return Ok(self.module_word(Dep::Builtin(surface)));
        }
        // Math.PI and friends are constants read as properties, not calls.
        if let Some(global) = self.global_name(&m.object)
            && let Some(k) = numeric_constant(&global, prop)
        {
            let node = m.node_id();
            let repr = self.node_repr(node);
            let c = if repr == Repr::Int && k.fract() == 0.0 {
                Const::Int(k as i64)
            } else {
                Const::F64(k.to_bits())
            };
            return Ok((RValue::Use(Operand::Const(c)), Ty::Num, repr));
        }
        // A pattern's own accessors, which are decided where it is written
        // and so are constants. Reading one through the table instead would
        // call `ts_regexp_source` on the receiver a compiled pattern has,
        // which is `undefined`: there is no object under a pattern, and not
        // building one is what a pattern is for.
        if self.node_ty(m.object.node_id()).inner() == &Ty::Regex
            && let Some(i) = self.regex_at(&m.object)
            && let Some(out) = self.regex_prop(i, prop)
        {
            return Ok(out);
        }
        let object = self.property_receiver(&m.object, m.node_id());
        if let Some(read) =
            self.member_through_shape_assertion(object, prop, None, &_ty, _repr)?
        {
            return Ok(read);
        }
        if let Some(read) = self.member_through_narrowed_union_prop(
            object,
            prop,
            None,
            node,
            (&_ty, _repr),
            m.span,
        )? {
            return Ok(read);
        }
        let (orv, ot, or_) = self.expr(object)?;
        let o = self.materialise(orv, ot.clone(), or_);
        self.member_on((o, ot, or_), prop, node, m.span)
    }

    /// Read a property off a receiver that has already been evaluated. Shared
    /// with the optional-chain lowering, which has to evaluate the object
    /// itself so it can test it first.
    /// A field every member of a union declares, read without narrowing.
    ///
    /// The members are laid out separately, so the field has no shared offset
    /// and the read is a switch over the tag the object already carries with
    /// one load per arm. What comes out is the same type whichever ran, which
    /// is what checking established before it got here.
    ///
    /// Its own function because a call through such a field wants the same
    /// switch: `x.go()` where every member declares `go` is this read and then
    /// a call through what it answered.
    /// The arms a union's switch over its layout number takes for the layouts
    /// it holds as a member, each going where that member's arm goes: they
    /// are read as the member, their fields sitting where its do.
    pub(in crate::build) fn alias_arms(&self, u: u32, arms: &mut Vec<(Const, BlockId)>) {
        for (_, layout, member) in self.a.union_arms(u) {
            if layout == member {
                continue;
            }
            let (Some(from), Some(to)) = (self.a.layout_id(&layout), self.a.layout_id(&member)) else { continue };
            let target = arms.iter().find(|(c, _)| *c == Const::Int(i64::from(to))).map(|(_, b)| *b);
            if let Some(block) = target {
                arms.push((Const::Int(i64::from(from)), block));
            }
        }
    }

    pub(in crate::build) fn union_field(
        &mut self,
        o: &Operand,
        u: u32,
        prop: &str,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<RValue> {
        let info = self.a.unions[u as usize].clone();
        let mut arms: Vec<(Const, BlockId)> = Vec::new();
        let mut bodies: Vec<(BlockId, FieldOwner, usize, crate::infer::Field)> = Vec::new();
        for (_, owner) in &info.members {
            let fields = self.a.member_fields(owner);
            let Some(id) = self.a.layout_id(owner) else {
                return err(self.file, span, "unknown object layout");
            };
            let Some(at) = fields.iter().position(|f| f.name == prop) else {
                return err(
                    self.file,
                    span,
                    format!("`{prop}` needs `{}` narrowed to one member first", info.tag),
                );
            };
            let b = self.fresh();
            arms.push((Const::Int(i64::from(id)), b));
            bodies.push((b, owner.clone(), at, fields[at].clone()));
        }
        self.alias_arms(u, &mut arms);
        let Some(l) = o.local() else {
            return err(self.file, span, "this field access is not supported yet in the MIR builder");
        };
        let idx = self.into_temp(RValue::UnionIndex(o.clone()), Ty::Num, Repr::Int);
        let out = self.temp(ty.clone(), repr);
        let join = self.fresh();
        let default = self.fresh();
        self.terminate(Term::Switch { scrutinee: idx, arms, default });
        for (b, owner, at, f) in bodies {
            self.start(b);
            let place = Place::Field { base: l, index: at as u32, owner };
            let (rv, _, _) = self.convert(RValue::Load(place), f.ty, f.repr, ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
        }
        // Every tag was written by a member of this union, so the default
        // cannot be reached; it answers the type's zero rather than trapping,
        // which is what an unreachable arm has to do to stay well formed.
        self.start(default);
        self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(zero_of(ty, repr))));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok(RValue::Use(Operand::Copy(Place::Local(out))))
    }

    /// Whether `owner` (a member of discriminated union `u`) matches the
    /// CFA-narrowed type `narrowed`, either directly or via a widened layout
    /// recorded in `union_arms(u)`.
    fn union_arm_matches_narrowed(&self, u: u32, owner: &FieldOwner, narrowed: &Ty) -> bool {
        match narrowed {
            Ty::Shape(s) | Ty::Iface(s) => {
                *owner == FieldOwner::Shape(*s)
                    || self.a.union_arms(u).iter().any(|(_, layout, member)| {
                        *layout == FieldOwner::Shape(*s) && member == owner
                    })
            }
            Ty::Class(c) => {
                matches!(owner, FieldOwner::Class(mc) if mc == c)
                    || self.a.union_arms(u).iter().any(|(_, layout, member)| {
                        matches!(layout, FieldOwner::Class(mc) if mc == c) && member == owner
                    })
            }
            Ty::Union(u2) => self.a.unions.get(*u2 as usize).is_some_and(|sub| {
                sub.members.iter().any(|(_, sm)| {
                    sm == owner
                        || self
                            .a
                            .union_arms(u)
                            .iter()
                            .any(|(_, layout, member)| layout == sm && member == owner)
                })
            }),
            _ => false,
        }
    }

    /// Read a field off a discriminated union whose value was CFA-narrowed to a
    /// narrower type (e.g. a single arm `Closing`), after a potentially mutating
    /// call could have overwritten the holding property with another arm (e.g.
    /// `Done`).
    ///
    /// Dispatches on the runtime `UnionIndex` header word so every arm of `u`
    /// that declares `prop` with a compatible type loads it at that arm's own
    /// exact offset, while arms lacking `prop` (or carrying an incompatible
    /// type) jump to `default` and trap via `ts_unknown_cast` instead of
    /// reading out of bounds.
    fn union_field_narrowed(
        &mut self,
        o: &Operand,
        u: u32,
        prop: &str,
        want: (&Ty, Repr),
        narrowed: &Ty,
        span: Span,
    ) -> R<RValue> {
        let (ty, repr) = want;
        let info = self.a.unions[u as usize].clone();
        let narrowed_field_ty: Option<Ty> = info.members.iter().find_map(|(_, owner)| {
            if self.union_arm_matches_narrowed(u, owner, narrowed) {
                self.a
                    .member_fields(owner)
                    .iter()
                    .find(|f| f.name == prop)
                    .map(|f| f.ty.clone())
            } else {
                None
            }
        });
        let mut arms: Vec<(Const, BlockId)> = Vec::new();
        let mut bodies: Vec<(BlockId, FieldOwner, usize, crate::infer::Field)> = Vec::new();
        for (_, owner) in &info.members {
            let fields = self.a.member_fields(owner);
            let Some(at) = fields.iter().position(|f| f.name == prop) else {
                continue;
            };
            let Some(id) = self.a.layout_id(owner) else {
                continue;
            };
            let field = &fields[at];
            let compat = self.union_arm_matches_narrowed(u, owner, narrowed)
                || field.ty == *ty
                || narrowed_field_ty.as_ref().is_some_and(|nt| field.ty == *nt)
                || {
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
                        no_views: false,
                        type_level: false,
                        js_erased: false,
                    };
                    relation.compatible_strict_any(&field.ty, ty) && widened.borrow().is_empty()
                };
            if !compat {
                continue;
            }
            let b = self.fresh();
            arms.push((Const::Int(i64::from(id)), b));
            bodies.push((b, owner.clone(), at, field.clone()));
        }
        self.alias_arms(u, &mut arms);
        let Some(l) = o.local() else {
            return err(
                self.file,
                span,
                "this field access is not supported yet in the MIR builder",
            );
        };
        let idx = self.into_temp(RValue::UnionIndex(o.clone()), Ty::Num, Repr::Int);
        let out = self.temp(ty.clone(), repr);
        let join = self.fresh();
        let default = self.fresh();
        self.terminate(Term::Switch { scrutinee: idx, arms, default });
        for (b, owner, at, f) in bodies {
            self.start(b);
            let receiver_at = match &owner {
                FieldOwner::Class(name) => self.a.receiver_field(name, prop),
                _ => None,
            };
            let place = Place::Field { base: l, index: at as u32, owner };
            if let Some(at_recv) = receiver_at {
                self.receiver_field_value(l, place.clone(), &f.ty, at_recv, prop)?;
            }
            let (rv, _, _) = self.convert(RValue::Load(place), f.ty, f.repr, ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
        }
        self.start(default);
        let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
        self.start(join);
        Ok(RValue::Use(Operand::Copy(Place::Local(out))))
    }

    /// Safe property read off a mutable-property union narrowed by CFA
    /// (`self.state.exit` where `self.state` has declared type `Ty::Union(u)`
    /// narrowed to a single arm `Closing`, after a call may have overwritten
    /// `self.state` with another arm such as `Done`).
    ///
    /// Evaluates the inner property at its un-narrowed `Ty::Union(u)` type
    /// (keeping Perceus drop dispatch sound too) and dispatches `prop` through
    /// `union_field_narrowed` (or the union tag reader when `prop == info.tag`).
    fn member_through_narrowed_union_prop(
        &mut self,
        obj_expr: &'a Expression<'a>,
        prop: &str,
        index_expr: Option<&'a Expression<'a>>,
        node: NodeId,
        want: (&Ty, Repr),
        span: Span,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let (want_ty, wr) = want;
        if matches!(want_ty.inner(), Ty::Never | Ty::Error)
            || self.a.cast_reads.contains(&node)
            || self.a.described_reads.contains(&node)
            || self.a.any_reads.contains(&node)
            || self.a.indexed_reads.contains(&node)
        {
            return Ok(None);
        }
        let inner_expr = obj_expr.without_parentheses();
        let (inner_obj_expr, inner_prop, inner_index_expr, inner_node, inner_span) =
            match inner_expr {
                Expression::StaticMemberExpression(inner) if !inner.optional => (
                    self.property_receiver(&inner.object, inner.node_id()),
                    std::borrow::Cow::Borrowed(inner.property.name.as_str()),
                    None,
                    inner.node_id(),
                    inner.span,
                ),
                Expression::ComputedMemberExpression(inner) if !inner.optional => {
                    let Some(crate::infer::IndexKey::Named(key)) =
                        self.a.index_plan(self.scope, inner.expression.node_id())
                    else {
                        return Ok(None);
                    };
                    (
                        self.property_receiver(&inner.object, inner.node_id()),
                        std::borrow::Cow::Owned(key.clone()),
                        Some(&inner.expression),
                        inner.node_id(),
                        inner.span,
                    )
                }
                _ => return Ok(None),
            };
        if self.a.worklet_port_types.contains_key(&inner_node)
            || self.a.implied_narrow.contains_key(&(self.scope, inner_node))
            || self.a.implied_narrow.contains_key(&(self.scope, obj_expr.node_id()))
            || self.a.cast_reads.contains(&inner_node)
            || self.a.described_reads.contains(&inner_node)
            || self.a.any_reads.contains(&inner_node)
            || self.a.indexed_reads.contains(&inner_node)
        {
            return Ok(None);
        }
        if matches!(
            inner_obj_expr.without_parentheses(),
            Expression::TSAsExpression(_) | Expression::Super(_) | Expression::ImportMeta(_)
        ) || self.enum_value(inner_obj_expr).is_some()
            || self.class_value(inner_obj_expr).is_some()
            || self.module_of(inner_obj_expr).is_some()
            || self.namespace_of(inner_obj_expr).is_some()
            || self.prototype_surface_of(inner_obj_expr).is_some()
            || self.global_name(inner_obj_expr).is_some()
            || crate::loader::global_object(inner_obj_expr).is_some()
        {
            return Ok(None);
        }
        let inner_obj_ty =
            if matches!(inner_obj_expr.without_parentheses(), Expression::ThisExpression(_)) {
                if self.detached {
                    return Ok(None);
                }
                self.this_local
                    .map(|l| self.body.ty_of(l).clone())
                    .or_else(|| self.node_ty_opt(inner_obj_expr.node_id()))
            } else {
                self.node_ty_opt(inner_obj_expr.node_id())
            };
        let Some(inner_obj_ty) = inner_obj_ty else {
            return Ok(None);
        };
        if inner_obj_ty.is_opt()
            || self.a.ext_property(&inner_obj_ty, inner_prop.as_ref(), false).is_some()
        {
            return Ok(None);
        }
        let declared_ty = match &inner_obj_ty {
            Ty::Shape(s) | Ty::Iface(s) => self
                .a
                .shapes
                .get(*s as usize)
                .and_then(|sh| sh.field(inner_prop.as_ref()))
                .map(|(_, f)| f.ty.clone()),
            Ty::Class(c) => self.a.classes.get(c).and_then(|ci| {
                if !self.a.class_member_visible(c, inner_prop.as_ref()) {
                    return None;
                }
                ci.field(inner_prop.as_ref())
                    .map(|(_, f)| f.ty.clone())
                    .or_else(|| ci.getters.get(inner_prop.as_ref()).map(|g| g.ret.clone()))
                    .or_else(|| self.a.proto_slot(c, inner_prop.as_ref()).map(|(_, f)| f.ty))
            }),
            _ => None,
        };
        let Some(declared_ty) = declared_ty else {
            return Ok(None);
        };
        let Ty::Union(u) = *declared_ty.inner() else {
            return Ok(None);
        };
        let Some(info) = self.a.unions.get(u as usize).cloned() else {
            return Ok(None);
        };
        let Some(narrowed_ty) = self.node_ty_opt(inner_node) else {
            return Ok(None);
        };
        if narrowed_ty.is_opt() {
            return Ok(None);
        }
        let narrowed_matches_union = match &narrowed_ty {
            Ty::Shape(s) | Ty::Iface(s) => {
                info.members.iter().any(|(_, o)| *o == FieldOwner::Shape(*s))
                    || self
                        .a
                        .union_arms(u)
                        .iter()
                        .any(|(_, l, _)| *l == FieldOwner::Shape(*s))
            }
            Ty::Class(c) => {
                info.members
                    .iter()
                    .any(|(_, o)| matches!(o, FieldOwner::Class(mc) if mc == c))
                    || self
                        .a
                        .union_arms(u)
                        .iter()
                        .any(|(_, l, _)| matches!(l, FieldOwner::Class(mc) if mc == c))
            }
            Ty::Union(u2) if *u2 != u => self.a.unions.get(*u2 as usize).is_some_and(|sub| {
                !sub.members.is_empty()
                    && sub.members.len() < info.members.len()
                    && sub.members.iter().all(|(_, sm)| {
                        info.members.iter().any(|(_, m)| m == sm)
                            || self.a.union_arms(u).iter().any(|(_, l, _)| l == sm)
                    })
            }),
            _ => false,
        };
        if !narrowed_matches_union {
            return Ok(None);
        }
        if self.a.ext_property(&narrowed_ty, prop, false).is_some() {
            return Ok(None);
        }
        if prop == "constructor"
            && crate::ty::made_by_constructor(&narrowed_ty)
            && matches!(want_ty.inner(), Ty::Fn(_) | Ty::Unknown | Ty::Any)
            && !self
                .a
                .data_member(&narrowed_ty, prop)
                .is_some_and(|d| matches!(d.inner(), Ty::Fn(_)))
        {
            return Ok(None);
        }
        if prop != info.tag {
            let narrowed_has_field = match &narrowed_ty {
                Ty::Shape(s) | Ty::Iface(s) => self
                    .a
                    .shapes
                    .get(*s as usize)
                    .is_some_and(|sh| sh.field(prop).is_some()),
                Ty::Class(c) => self
                    .a
                    .classes
                    .get(c)
                    .is_some_and(|ci| !ci.getters.contains_key(prop) && ci.field(prop).is_some()),
                Ty::Union(u2) => self.a.unions.get(*u2 as usize).is_some_and(|sub| {
                    sub.members
                        .iter()
                        .all(|(_, o)| self.a.member_fields(o).iter().any(|f| f.name == prop))
                }),
                _ => false,
            };
            if !narrowed_has_field {
                return Ok(None);
            }
            let has_narrowed_arm = info.members.iter().any(|(_, owner)| {
                self.union_arm_matches_narrowed(u, owner, &narrowed_ty)
                    && self.a.layout_id(owner).is_some()
                    && self.a.member_fields(owner).iter().any(|f| f.name == prop)
            });
            if !has_narrowed_arm {
                return Ok(None);
            }
        }
        let (union_rv, union_ty, union_repr) = if let Some(nested) = self
            .member_through_narrowed_union_prop(
                inner_obj_expr,
                inner_prop.as_ref(),
                inner_index_expr,
                inner_node,
                (&declared_ty, Repr::F64),
                inner_span,
            )?
        {
            nested
        } else {
            let prev_no_narrow = std::mem::replace(&mut self.no_narrow, false);
            let base_read = self.expr(inner_obj_expr);
            self.no_narrow = prev_no_narrow;
            let (base_rv, base_ty, base_repr) = base_read?;
            if *base_ty.inner() == Ty::Never {
                return Ok(Some((
                    RValue::Use(Operand::Const(Const::Undef)),
                    Ty::Never,
                    Repr::F64,
                )));
            }
            let base_o = self.materialise(base_rv, base_ty.clone(), base_repr);
            let base_o = if let Some(idx) = inner_index_expr {
                let impure = self.rest_impure(std::iter::once(Some(idx)));
                let base_o = self.snapshot(base_o, &base_ty, base_repr, impure);
                let (krv, kt, kr) = self.expr(idx)?;
                let _ = self.materialise(krv, kt, kr);
                base_o
            } else {
                base_o
            };
            self.member_on_as(
                (base_o, base_ty, base_repr),
                inner_prop.as_ref(),
                declared_ty.clone(),
                Repr::F64,
                Some(inner_node),
                inner_span,
            )?
        };
        if *union_ty.inner() == Ty::Never {
            return Ok(Some((
                RValue::Use(Operand::Const(Const::Undef)),
                Ty::Never,
                Repr::F64,
            )));
        }
        let union_o = self.materialise(union_rv, union_ty.clone(), union_repr);
        let union_o = if let Some(idx) = index_expr {
            let impure = self.rest_impure(std::iter::once(Some(idx)));
            let union_o = self.snapshot(union_o, &union_ty, union_repr, impure);
            let (krv, kt, kr) = self.expr(idx)?;
            let _ = self.materialise(krv, kt, kr);
            union_o
        } else {
            union_o
        };
        let union_o = if union_ty.is_opt() {
            let nullish = self.is_nullish(union_o.clone(), &union_ty);
            let (bad, ok) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: nullish, then: bad, else_: ok });
            self.start(bad);
            let refuse = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(refuse));
            self.terminate(Term::Unreachable);
            self.start(ok);
            let (urv, ut, ur) = self.convert(
                RValue::Use(union_o),
                union_ty,
                union_repr,
                &Ty::Union(u),
                Repr::F64,
            );
            self.materialise(urv, ut, ur)
        } else {
            union_o
        };
        if prop == info.tag {
            return self
                .member_on_as(
                    (union_o, Ty::Union(u), Repr::F64),
                    prop,
                    want_ty.clone(),
                    wr,
                    Some(node),
                    span,
                )
                .map(Some);
        }
        let rv = self.union_field_narrowed(&union_o, u, prop, (want_ty, wr), &narrowed_ty, span)?;
        Ok(Some((rv, want_ty.clone(), wr)))
    }

    /// A class's own name and its constructor's length, where the class is
    /// written by name and declares no static of either name: constants of
    /// the declaration.
    fn class_constant(&mut self, class: &str, prop: &str) -> Option<(RValue, Ty, Repr)> {
        let info = self.a.classes.get(class)?;
        match prop {
            "name" => {
                let name = self.class_js_name(class);
                Some((RValue::Use(Operand::Const(Const::Str(self.intern(&name)))), Ty::Str, Repr::F64))
            }
            "length" => Some((RValue::Use(Operand::Const(Const::F64((info.ctor_length as f64).to_bits()))), Ty::Num, Repr::F64)),
            _ => None,
        }
    }

    pub(in crate::build) fn property_receiver(&self, object: &'a Expression<'a>, node: NodeId) -> &'a Expression<'a> {
        if self.a.cast_reads.contains(&node) {
            crate::infer::cast_to_any(object).unwrap_or(object)
        } else {
            object
        }
    }

    pub(in crate::build) fn require_property_receiver(&mut self, value: Operand) {
        let check = self.rt_call("ts_require_property_receiver", vec![value], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(check));
    }

    pub(in crate::build) fn check_function_property_storage(&mut self, name: &str) {
        if crate::api::function_property_needs_descriptor(name) {
            self.refuse("intrinsic function properties require their property descriptors");
        }
    }

    pub(in crate::build) fn check_function_property_write(&mut self, name: &str) {
        if crate::api::function_property_write_needs_descriptor(name) {
            self.refuse("intrinsic function properties require their property descriptors");
        }
    }

    pub(in crate::build) fn is_declared_function_property(&self, function: &Operand, name: &str) -> bool {
        function.local().is_some_and(|id| {
            matches!(
                self.body.locals[id as usize].ty.inner(),
                Ty::Fn(sig) if sig.properties.is_some_and(|shape| {
                    let sh = &self.a.shapes[shape as usize];
                    sh.field(name).is_some() || sh.accessor(true, name).is_some()
                })
            )
        })
    }

    /// The closure under `(f as any)` where `f` holds one of several
    /// functions: every member is a closure pointer under its tag.
    pub(in crate::build) fn closure_under_any(&mut self, object: &'a Expression<'a>) -> R<Operand> {
        let Expression::TSAsExpression(a) = object.without_parentheses() else {
            return err(self.file, object.span(), "a function's property is read through `as any`");
        };
        let (rv, t, r) = self.expr(&a.expression)?;
        // An absent one is node's `TypeError` for reading off `undefined`.
        let (rv, t, r) = if t.is_opt() {
            let held = self.materialise(rv, t.clone(), r);
            self.assert_present(held.clone(), &t);
            self.convert(RValue::Use(held), t.clone(), r, t.inner(), Repr::F64)
        } else {
            (rv, t, r)
        };
        let held = self.materialise(rv, t.clone(), r);
        let Some(Ty::Fn(first)) = self.a.tagged_members(t.inner()).and_then(|ms| ms.into_iter().next()) else {
            return Ok(held);
        };
        let rv = self.sum_get(t.inner(), &Ty::Fn(std::sync::Arc::clone(&first)), held);
        Ok(self.into_temp(rv, Ty::Fn(first), Repr::F64))
    }

    fn function_property_get_inner(&mut self, function: Operand, name: &str, ty: &Ty, repr: Repr, check: bool) -> (RValue, Ty, Repr) {
        if check {
            self.check_function_property_storage(name);
        }
        let name = Operand::Const(Const::Str(self.intern(name)));
        let value = self.rt_call(
            "ts_function_property_get",
            vec![function, name, Operand::Const(Const::Int(1))],
            Ty::Unknown,
            Repr::F64,
        );
        self.convert(value, Ty::Unknown, Repr::F64, ty, repr)
    }

    pub(in crate::build) fn function_property_get(&mut self, function: Operand, name: &str, ty: &Ty, repr: Repr) -> (RValue, Ty, Repr) {
        let check = !self.is_declared_function_property(&function, name);
        self.function_property_get_inner(function, name, ty, repr, check)
    }

    /// Inheritance depth of `k` (0 for a root class).
    fn class_depth(&self, k: &str) -> usize {
        let mut n = 0usize;
        let mut at = self.a.classes.get(k).and_then(|ci| ci.base.clone());
        while let Some(b) = at {
            n += 1;
            at = self.a.classes.get(&b).and_then(|ci| ci.base.clone());
        }
        n
    }

    /// Canonical `Object` constructor function value (`Object.prototype.constructor`).
    fn object_constructor_value(&mut self, span: Span) -> R<(RValue, Ty, Repr)> {
        let member = crate::api::find("Object.prototype", "constructor")
            .expect("Object.prototype.constructor");
        self.api_as_value(member, span)
    }

    /// Constructor function value for an instance of `class`: loads the
    /// per-instance `#constructor$<class>` field for non-global class closures
    /// (such as `Data.TaggedClass(...)`), otherwise returns the static/global
    /// constructor value.
    fn constructor_of_instance(&mut self, object: Operand, class: &str, span: Span) -> R<(RValue, Ty, Repr)> {
        if let Some(local) = self.a.class_closures.get(class).cloned()
            && !local.global
            && let Some((index, field)) = self
                .a
                .classes
                .get(class)
                .and_then(|ci| ci.field(&local.constructor_field))
                .map(|(i, f)| (i, f.clone()))
        {
            let class_ty = Ty::Class(class.to_string());
            let obj_local = match object.local() {
                Some(l) if self.body.locals[l as usize].ty == class_ty => l,
                _ => self
                    .into_temp(RValue::Use(object), class_ty, Repr::F64)
                    .local()
                    .expect("materialised class"),
            };
            return Ok((
                RValue::Load(Place::Field {
                    base: obj_local,
                    index: index as u32,
                    owner: FieldOwner::Class(class.to_string()),
                }),
                field.ty,
                Repr::F64,
            ));
        }
        self.constructor_value(class, span)
    }

    /// `x.constructor` for a plain structural shape: own `"constructor"` field
    /// if declared, `undefined` for `null_proto` shapes, otherwise the
    /// canonical `Object` constructor.
    fn constructor_of_shape(
        &mut self,
        object: Operand,
        shape: u32,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        if let Some((index, field)) = self
            .a
            .shapes
            .get(shape as usize)
            .and_then(|sh| sh.field("constructor"))
            .map(|(i, f)| (i, f.clone()))
        {
            let shape_ty = Ty::Shape(shape);
            let obj_local = match object.local() {
                Some(l) if self.body.locals[l as usize].ty == shape_ty => l,
                _ => self
                    .into_temp(RValue::Use(object), shape_ty, Repr::F64)
                    .local()
                    .expect("materialised shape"),
            };
            let load = RValue::Load(Place::Field {
                base: obj_local,
                index: index as u32,
                owner: FieldOwner::Shape(shape),
            });
            return Ok(self.convert(load, field.ty, field.repr, ty, repr));
        }
        if self.a.shapes.get(shape as usize).is_some_and(|sh| sh.null_proto) {
            return Ok(self.convert(
                RValue::Use(Operand::Const(Const::Undef)),
                Ty::Undef,
                Repr::F64,
                ty,
                repr,
            ));
        }
        if !matches!(ty.inner(), Ty::Unknown | Ty::Any)
            || self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some()
        {
            let (rv, made, r) = self.object_constructor_value(span)?;
            return Ok(self.convert(rv, made, r, ty, repr));
        }
        let stop = self.rt_call("ts_constructor_unbuilt", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(stop));
        self.terminate(Term::Unreachable);
        let dead = self.fresh();
        self.start(dead);
        Ok((RValue::Use(Operand::Const(Const::Undef)), ty.clone(), repr))
    }

    /// `x.constructor` for a dynamic `Dict` record: own `"constructor"` entry
    /// if present, `undefined` for null-prototype records (`Object.create(null)`),
    /// custom prototype's `"constructor"` property if present, otherwise the
    /// canonical `Object` constructor.
    fn constructor_of_dict(
        &mut self,
        dict: Operand,
        of: &Ty,
        recv_unknown: Option<Operand>,
        ty: &Ty,
        repr: Repr,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let ctor_key = Operand::Const(Const::Str(self.intern("constructor")));
        let out = self.temp(ty.clone(), repr);
        let join = self.fresh();

        let has_own = self.rt_call("ts_map_has_str", vec![dict.clone(), ctor_key.clone()], Ty::Bool, Repr::Int);
        let has_own = self.into_temp(has_own, Ty::Bool, Repr::Int);
        let (own_bb, check_null_bb) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: has_own, then: own_bb, else_: check_null_bb });

        self.start(own_bb);
        let own_rv = self.rt_call("ts_map_get_str_unknown_own", vec![dict.clone(), ctor_key.clone()], Ty::Unknown, Repr::F64);
        let (own_rv, _, _) = self.convert(own_rv, Ty::Unknown, Repr::F64, ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), own_rv));
        self.terminate(Term::Goto(join));

        self.start(check_null_bb);
        let is_null = self.rt_call("ts_map_is_null_proto", vec![dict.clone()], Ty::Bool, Repr::Int);
        let is_null = self.into_temp(is_null, Ty::Bool, Repr::Int);
        let (null_bb, check_proto_bb) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: is_null, then: null_bb, else_: check_proto_bb });

        self.start(null_bb);
        let (undef_rv, _, _) = self.convert(
            RValue::Use(Operand::Const(Const::Undef)),
            Ty::Undef,
            Repr::F64,
            ty,
            repr,
        );
        self.emit(StmtKind::Assign(Place::Local(out), undef_rv));
        self.terminate(Term::Goto(join));

        self.start(check_proto_bb);
        let proto_rv = self.rt_call("ts_map_get_proto", vec![dict.clone()], Ty::Unknown, Repr::F64);
        let proto = self.into_temp(proto_rv, Ty::Unknown, Repr::F64);
        let has_proto = self.into_temp(
            RValue::Binary(BinOp::Ne, proto.clone(), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        let (proto_bb, default_bb) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: has_proto, then: proto_bb, else_: default_bb });

        self.start(proto_bb);
        let receiver = match recv_unknown {
            Some(u) => u,
            None if self.can_widen_to_unknown(of) => {
                let (urv, ut, ur) = self.convert(RValue::Use(dict), of.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
                self.materialise(urv, ut, ur)
            }
            None => Operand::Const(Const::Undef),
        };
        let getter = self.map_proto_getter();
        let pv = self.user_call(getter, vec![proto, ctor_key, receiver], Ty::Unknown, Repr::F64);
        let pv = self.into_temp(pv, Ty::Unknown, Repr::F64);
        let found = self.into_temp(
            RValue::Binary(BinOp::Ne, pv.clone(), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        let proto_hit_bb = self.fresh();
        self.terminate(Term::If { cond: found, then: proto_hit_bb, else_: default_bb });

        self.start(proto_hit_bb);
        let (prv, _, _) = self.convert(RValue::Use(pv), Ty::Unknown, Repr::F64, ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), prv));
        self.terminate(Term::Goto(join));

        self.start(default_bb);
        if !matches!(ty.inner(), Ty::Unknown | Ty::Any)
            || self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some()
        {
            let (rv, made, r) = self.object_constructor_value(span)?;
            let (rv, _, _) = self.convert(rv, made, r, ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
        } else {
            let stop = self.rt_call("ts_constructor_unbuilt", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(stop));
            self.terminate(Term::Unreachable);
        }

        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty.clone(), repr))
    }

    /// `x.constructor`: the constructor function for an object value.
    ///
    /// Handles class instances (including polymorphic subclasses via
    /// `IsExactClass` and non-global class closures via their `#constructor$`
    /// instance field), plain structural shapes, dynamic `Dict` records
    /// (own `"constructor"`, null-prototype `undefined`, custom prototype
    /// lookup, and default `Object`), and dynamic `unknown`/`any` values via
    /// `ts.ctor_of.unknown`.
    fn constructor_of(&mut self, object: Operand, of: &Ty, ty: &Ty, repr: Repr, span: Span) -> R<(RValue, Ty, Repr)> {
        if matches!(of, Ty::Iface(_) | Ty::Sum(_) | Ty::Union(_))
            || (matches!(of, Ty::Described) && self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some())
        {
            let (rv, ut, ur) = self.convert(RValue::Use(object), of.clone(), Repr::F64, &Ty::Unknown, Repr::F64);
            let inner = self.materialise(rv, ut, ur);
            return self.constructor_of(inner, &Ty::Unknown, ty, repr, span);
        }
        if matches!(of, Ty::Unknown | Ty::Any) {
            let helper = if let Some(name) = &self.ctor_of_unknown_helper {
                name.clone()
            } else {
                let name = "ts.ctor_of.unknown".to_string();
                self.ctor_of_unknown_helper = Some(name.clone());
                if self.defer_witnesses {
                    self.defer_helper(crate::build::DeferredHelper::CtorOfUnknown {
                        name: name.clone(),
                    });
                } else {
                    let built = self.build_ctor_of_unknown_body(&name)?;
                    self.extra.push(built);
                }
                name
            };
            let call = self.user_call(helper, vec![object], Ty::Unknown, Repr::F64);
            return Ok(self.convert(call, Ty::Unknown, Repr::F64, ty, repr));
        }
        if let Ty::Shape(s) = of {
            return self.constructor_of_shape(object, *s, ty, repr, span);
        }
        if matches!(of, Ty::Dict(_)) {
            return self.constructor_of_dict(object, of, None, ty, repr, span);
        }
        if let Ty::Class(class) = of
            && self.a.classes.contains_key(class)
            && crate::infer::Infer::native_of(self.a, class).is_none()
        {
            let mut family: Vec<String> = self
                .a
                .class_values(class)
                .into_iter()
                .filter(|k| {
                    self.live_classes_filter.as_ref().is_none_or(|live| live.contains(k.as_str()))
                        && self.is_constructible_class(k)
                })
                .collect();
            family.sort_by_key(|k| std::cmp::Reverse(self.class_depth(k)));
            if family.len() == 1 {
                let (rv, made, r) = self.constructor_of_instance(object, &family[0], span)?;
                return Ok(self.convert(rv, made, r, ty, repr));
            }
            if family.len() > 1 {
                let key = (class.clone(), ty.clone(), repr);
                let helper = if let Some(name) = self.ctor_of_helpers.get(&key) {
                    name.clone()
                } else {
                    let name = format!("ts.ctor_of.{}.{}", crate::build::sanitise(class), self.ctor_of_helpers.len());
                    let saved = self.swap_out();
                    let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
                    self.body = Body::new(name.clone(), (ty.clone(), repr));
                    self.body.small = true;
                    let input = self.body.new_local(Ty::Class(class.clone()), Repr::F64, None);
                    self.body.params.push(input);
                    let entry = self.fresh();
                    self.start_entry(entry);
                    let recv = Operand::Copy(Place::Local(input));
                    let out = self.temp(ty.clone(), repr);
                    let join = self.fresh();
                    let last_is_class = family.last().is_some_and(|last| last == class);
                    let check_len = if last_is_class { family.len() - 1 } else { family.len() };
                    let mut res: R<()> = Ok(());
                    for k in &family[..check_len] {
                        let test = RValue::IsExactClass { value: recv.clone(), base: class.clone(), class: k.clone() };
                        let hit = self.into_temp(test, Ty::Bool, Repr::Int);
                        let (yes, no) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: hit, then: yes, else_: no });
                        self.start(yes);
                        match self.constructor_of_instance(recv.clone(), k, span) {
                            Ok((rv, made, r)) => {
                                let (rv, _, _) = self.convert(rv, made, r, ty, repr);
                                self.emit(StmtKind::Assign(Place::Local(out), rv));
                                self.terminate(Term::Goto(join));
                            }
                            Err(e) => {
                                res = Err(e);
                                break;
                            }
                        }
                        self.start(no);
                    }
                    if res.is_ok() {
                        if last_is_class {
                            match self.constructor_of_instance(recv, class, span) {
                                Ok((rv, made, r)) => {
                                    let (rv, _, _) = self.convert(rv, made, r, ty, repr);
                                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                                    self.terminate(Term::Goto(join));
                                }
                                Err(e) => {
                                    res = Err(e);
                                }
                            }
                        } else {
                            self.terminate(Term::Unreachable);
                        }
                    }
                    if res.is_ok() {
                        self.start(join);
                        self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
                    }
                    let built = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
                    self.unwind_entry = saved_unwind_entry;
                    self.swap_in(saved);
                    res?;
                    self.extra.push(built);
                    self.ctor_of_helpers.insert(key, name.clone());
                    name
                };
                let call = self.user_call(helper, vec![object], ty.clone(), repr);
                return Ok((call, ty.clone(), repr));
            }
        }
        let stop = self.rt_call("ts_constructor_unbuilt", vec![], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(stop));
        self.terminate(Term::Unreachable);
        let dead = self.fresh();
        self.start(dead);
        Ok((RValue::Use(Operand::Const(Const::Undef)), ty.clone(), repr))
    }

    fn is_constructible_class(&self, k: &str) -> bool {
        self.a.classes.get(k).is_some_and(|ci| !ci.is_abstract)
            && !self.a.unbuilt_classes.contains(k)
            && !self.a.proto_objects.values().any(|p| p == k)
            && !self.a.synth_errors.iter().any(|e| e == k)
            && !matches!(
                k,
                "Error"
                    | "AggregateError"
                    | "CancellationError"
                    | "ErrnoException"
                    | "DOMException"
                    | "SuppressedError"
            )
            && crate::infer::Infer::native_of(self.a, k).is_none()
            && self.a.class_closures.get(k).is_none_or(|local| {
                local.global
                    || self
                        .a
                        .classes
                        .get(k)
                        .and_then(|ci| ci.field(&local.constructor_field))
                        .is_some()
            })
    }

    fn is_unknown_ctor_class(&self, t: &Ty) -> bool {
        matches!(
            t,
            Ty::Class(k)
                if (self.a.class_values.contains(k) || self.a.instantiated.contains(k))
                    && self.is_constructible_class(k)
        )
    }

    fn unknown_ctor_family(&self, class: &str) -> Vec<String> {
        let mut family: Vec<String> = self
            .a
            .class_values(class)
            .into_iter()
            .filter(|k| {
                self.live_classes_filter.as_ref().is_none_or(|live| live.contains(k.as_str()))
                    && self.is_unknown_ctor_class(&Ty::Class(k.clone()))
            })
            .collect();
        family.sort_by_key(|k| std::cmp::Reverse(self.class_depth(k)));
        family
    }

    fn has_unknown_ctor_class(&self, t: &Ty) -> bool {
        matches!(t, Ty::Class(k) if !self.unknown_ctor_family(k).is_empty())
    }

    pub(in crate::build) fn build_ctor_of_unknown_body(&mut self, name: &str) -> R<Body> {
        let saved = self.swap_out();
        let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
        self.body = Body::new(name.to_string(), (Ty::Unknown, Repr::F64));
        self.body.small = true;
        let input = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.push(input);
        let entry = self.fresh();
        self.start_entry(entry);
        let recv = Operand::Copy(Place::Local(input));
        let out = self.temp(Ty::Unknown, Repr::F64);
        let join = self.fresh();
        let self_sym = name.to_string();
        let built = (|| -> R<()> {
            if self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some() {
                let dtag = self.desc_tag(&Ty::Unknown);
                let tag = self.into_temp(RValue::SumTag(recv.clone()), Ty::Num, Repr::Int);
                let is_desc = self.into_temp(
                    RValue::Binary(BinOp::Eq, tag, Operand::Const(Const::Int(i64::from(dtag)))),
                    Ty::Bool,
                    Repr::Int,
                );
                let non_null = self.into_temp(
                    RValue::Binary(BinOp::Ne, recv.clone(), Operand::Const(Const::Null)),
                    Ty::Bool,
                    Repr::Int,
                );
                let non_undef = self.into_temp(
                    RValue::Binary(BinOp::Ne, recv.clone(), Operand::Const(Const::Undef)),
                    Ty::Bool,
                    Repr::Int,
                );
                let present = self.into_temp(RValue::Binary(BinOp::BitAnd, non_null, non_undef), Ty::Bool, Repr::Int);
                let both = self.into_temp(RValue::Binary(BinOp::BitAnd, is_desc, present), Ty::Bool, Repr::Int);
                let (sw_bb, after_desc) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: both, then: sw_bb, else_: after_desc });

                let mut arms: Vec<(Const, BlockId)> = Vec::new();
                let mut obj_ctor_bb: Option<BlockId> = None;
                let mut null_proto_bb: Option<BlockId> = None;
                let mut iface_bb: Option<(BlockId, Ty)> = None;
                let mut desc_dict_bb: Option<BlockId> = None;
                let mut custom_shapes: Vec<(BlockId, u32)> = Vec::new();
                let mut class_arms: Vec<(BlockId, String)> = Vec::new();
                let entries: Vec<(i64, Ty)> = self
                    .live_described_ids()
                    .map(|(id, t)| (id, t.clone()))
                    .collect();
                for (id, t) in entries {
                    match &t {
                        Ty::Shape(s) => {
                            let has_own_ctor = self
                                .a
                                .shapes
                                .get(*s as usize)
                                .and_then(|sh| sh.field("constructor"))
                                .is_some();
                            if has_own_ctor {
                                let bb = self.fresh();
                                arms.push((Const::Int(id), bb));
                                custom_shapes.push((bb, *s));
                            } else if self.a.shapes.get(*s as usize).is_some_and(|sh| sh.null_proto) {
                                let bb = *null_proto_bb.get_or_insert_with(|| self.fresh());
                                arms.push((Const::Int(id), bb));
                            } else {
                                let bb = *obj_ctor_bb.get_or_insert_with(|| self.fresh());
                                arms.push((Const::Int(id), bb));
                            }
                        }
                        Ty::Iface(_) => {
                            let (bb, _) = iface_bb.get_or_insert_with(|| (self.fresh(), t.clone()));
                            arms.push((Const::Int(id), *bb));
                        }
                        Ty::Dict(_) => {
                            let bb = *desc_dict_bb.get_or_insert_with(|| self.fresh());
                            arms.push((Const::Int(id), bb));
                        }
                        Ty::Class(k) if self.has_unknown_ctor_class(&t) => {
                            let bb = self.fresh();
                            arms.push((Const::Int(id), bb));
                            class_arms.push((bb, k.clone()));
                        }
                        _ => {}
                    }
                }
                self.start(sw_bb);
                if arms.is_empty() {
                    self.terminate(Term::Goto(after_desc));
                } else {
                    let did = self.into_temp(RValue::DescId(recv.clone()), Ty::Num, Repr::Int);
                    self.terminate(Term::Switch { scrutinee: did, arms, default: after_desc });
                }
                if let Some(bb) = obj_ctor_bb {
                    self.start(bb);
                    let (rv, made, r) = self.object_constructor_value(self.span)?;
                    let (rv, _, _) = self.convert(rv, made, r, &Ty::Unknown, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                }
                if let Some(bb) = null_proto_bb {
                    self.start(bb);
                    let (rv, _, _) = self.convert(
                        RValue::Use(Operand::Const(Const::Undef)),
                        Ty::Undef,
                        Repr::F64,
                        &Ty::Unknown,
                        Repr::F64,
                    );
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                }
                if let Some((bb, sample_iface)) = iface_bb {
                    self.start(bb);
                    let raw = RValue::SumGet {
                        value: recv.clone(),
                        ty: sample_iface.clone(),
                        slot: crate::ty::SumSlot::Desc,
                    };
                    let obj = self.into_temp(raw, sample_iface.clone(), Repr::F64);
                    let (urv, _, _) = self.convert(RValue::Use(obj), sample_iface, Repr::F64, &Ty::Unknown, Repr::F64);
                    let inner = self.materialise(urv, Ty::Unknown, Repr::F64);
                    let call = self.user_call(self_sym.clone(), vec![inner], Ty::Unknown, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), call));
                    self.terminate(Term::Goto(join));
                }
                if let Some(bb) = desc_dict_bb {
                    self.start(bb);
                    let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
                    let raw = RValue::SumGet {
                        value: recv.clone(),
                        ty: dict_ty.clone(),
                        slot: crate::ty::SumSlot::Desc,
                    };
                    let obj = self.into_temp(raw, dict_ty.clone(), Repr::F64);
                    let (rv, _, _) = self.constructor_of_dict(
                        obj,
                        &dict_ty,
                        Some(recv.clone()),
                        &Ty::Unknown,
                        Repr::F64,
                        self.span,
                    )?;
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                }
                for (bb, s) in custom_shapes {
                    self.start(bb);
                    let st = Ty::Shape(s);
                    let raw = RValue::SumGet { value: recv.clone(), ty: st.clone(), slot: crate::ty::SumSlot::Desc };
                    let obj = self.into_temp(raw, st, Repr::F64);
                    let (rv, _, _) = self.constructor_of_shape(obj, s, &Ty::Unknown, Repr::F64, self.span)?;
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                }
                for (bb, k) in class_arms {
                    self.start(bb);
                    let ct = Ty::Class(k.clone());
                    let raw = RValue::SumGet { value: recv.clone(), ty: ct.clone(), slot: crate::ty::SumSlot::Desc };
                    let obj = self.into_temp(raw, ct.clone(), Repr::F64);
                    let (rv, _, _) = self.constructor_of(obj, &ct, &Ty::Unknown, Repr::F64, self.span)?;
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                }
                self.start(after_desc);
            }
            let dict_ty = Ty::Dict(Arc::new(Ty::Unknown));
            let (rv, test_ty, tr) = self.instance_value_test(recv.clone(), &Ty::Unknown, &dict_ty)?;
            let is_dict = self.materialise(rv, test_ty, tr);
            let (dict_bb, miss_bb) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: is_dict, then: dict_bb, else_: miss_bb });

            self.start(dict_bb);
            let dict_rv = self.sum_get(&Ty::Unknown, &dict_ty, recv.clone());
            let dict_val = self.into_temp(dict_rv, dict_ty.clone(), Repr::F64);
            let (rv, _, _) = self.constructor_of_dict(
                dict_val,
                &dict_ty,
                Some(recv),
                &Ty::Unknown,
                Repr::F64,
                self.span,
            )?;
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));

            self.start(miss_bb);
            let stop = self.rt_call("ts_constructor_unbuilt", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(stop));
            self.terminate(Term::Unreachable);

            self.start(join);
            self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
            Ok(())
        })();
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.unwind_entry = saved_unwind_entry;
        self.swap_in(saved);
        built?;
        Ok(body)
    }

    /// `x.constructor.name`: dispatch directly to the class's source name
    /// without constructing callable constructor closures or adapters.
    fn constructor_name_of(&mut self, object: Operand, class: &str, ty: &Ty, repr: Repr) -> (RValue, Ty, Repr) {
        let depth = |k: &str| {
            let mut n = 0usize;
            let mut at = self.a.classes.get(k).and_then(|ci| ci.base.clone());
            while let Some(b) = at {
                n += 1;
                at = self.a.classes.get(&b).and_then(|ci| ci.base.clone());
            }
            n
        };
        let mut family = self.a.class_values(class);
        family.sort_by_key(|k| std::cmp::Reverse(depth(k)));
        if family.len() <= 1 {
            let js_name = self.class_js_name(class);
            let id = self.intern(&js_name);
            let rv = RValue::Use(Operand::Const(Const::Str(id)));
            return self.convert(rv, Ty::Str, Repr::F64, ty, repr);
        }
        let helper = if let Some(name) = self.ctor_name_helpers.get(class) {
            name.clone()
        } else {
            let name = format!("ts.ctor_name.{}.{}", crate::build::sanitise(class), self.ctor_name_helpers.len());
            let saved = self.swap_out();
            self.body = Body::new(name.clone(), (Ty::Str, Repr::F64));
            self.body.small = true;
            let input = self.body.new_local(Ty::Class(class.to_string()), Repr::F64, None);
            self.body.params.push(input);
            let entry = self.fresh();
            self.start_entry(entry);
            let recv = Operand::Copy(Place::Local(input));
            let out = self.temp(Ty::Str, Repr::F64);
            let join = self.fresh();
            for k in &family {
                let test = RValue::IsExactClass { value: recv.clone(), base: class.to_string(), class: k.clone() };
                let hit = self.into_temp(test, Ty::Bool, Repr::Int);
                let (yes, no) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: hit, then: yes, else_: no });
                self.start(yes);
                let js_name = self.class_js_name(k);
                let id = self.intern(&js_name);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Str(id)))));
                self.terminate(Term::Goto(join));
                self.start(no);
            }
            self.terminate(Term::Unreachable);
            self.start(join);
            self.terminate(Term::Return(Some(Operand::Copy(Place::Local(out)))));
            let built = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
            self.swap_in(saved);
            self.extra.push(built);
            self.ctor_name_helpers.insert(class.to_string(), name.clone());
            name
        };
        let call = self.user_call(helper, vec![object], Ty::Str, Repr::F64);
        self.convert(call, Ty::Str, Repr::F64, ty, repr)
    }

    /// A property of a function as a program reads it: the entry of that
    /// name, or what a getter defined under it answers.
    ///
    /// A getter is in the function's table under the accessor's name. Whether
    /// the function at hand has one is not in a type that declares the member
    /// plainly, so the table is asked, and only for a name some function in
    /// this program was given a getter under.
    /// A function's own `name` or `length`, which the table the program
    /// writes for its functions answers, where no static of a class stands
    /// in for it.
    pub(in crate::build) fn function_meta(&mut self, function: Operand, base: &Ty, prop: &str) -> Option<(RValue, Ty)> {
        let Ty::Fn(signature) = base.inner() else { return None };
        if !matches!(prop, "name" | "length")
            || crate::infer::class_constructed(signature).is_some_and(|c| self.a.static_member(&c, prop).is_some())
        {
            return None;
        }
        self.fn_meta_used = true;
        let (helper, t) = if prop == "name" { ("ts_fn_name", Ty::Str) } else { ("ts_fn_length", Ty::Num) };
        Some((self.rt_call(helper, vec![function], t.clone(), Repr::F64), t))
    }

    pub(in crate::build) fn function_property_read(&mut self, function: Operand, name: &str, ty: &Ty, repr: Repr) -> R<(RValue, Ty, Repr)> {
        let declared = self.is_declared_function_property(&function, name);
        self.function_property_read_inner(function, name, ty, repr, declared)
    }

    pub(in crate::build) fn function_property_read_inner(&mut self, function: Operand, name: &str, ty: &Ty, repr: Repr, declared: bool) -> R<(RValue, Ty, Repr)> {
        let accessor = crate::infer::accessor_field(true, name);
        if !self.a.shapes.iter().any(|sh| sh.field(&accessor).is_some()) {
            return Ok(self.function_property_get_inner(function, name, ty, repr, !declared));
        }
        let (rv, gt, gr) = self.function_property_get_inner(function.clone(), &accessor, &Ty::Unknown, Repr::F64, false);
        let held = self.materialise(rv, gt, gr);
        let out = self.temp(ty.clone(), repr);
        let (plain, got, join) = (self.fresh(), self.fresh(), self.fresh());
        let absent = self.into_temp(RValue::Binary(BinOp::Eq, held.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
        self.terminate(Term::If { cond: absent, then: plain, else_: got });
        self.start(plain);
        let (rv, _, _) = self.function_property_get_inner(function, name, ty, repr, !declared);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(got);
        let getter = function_getter();
        let (rv, gt, gr) = self.convert_unguarded(RValue::Use(held), Ty::Unknown, Repr::F64, &getter, Repr::F64);
        let getter_value = self.materialise(rv, gt, gr);
        let call = self.closure_call(Callee::Closure(getter_value), Vec::new(), 0, Ty::Unknown, Repr::F64);
        let answered = self.into_temp(call, Ty::Unknown, Repr::F64);
        let (rv, at, ar) = self.checked_narrow(RValue::Use(answered), Ty::Unknown, Repr::F64, ty)?;
        let (rv, _, _) = self.convert(rv, at, ar, ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty.clone(), repr))
    }

    pub(in crate::build) fn function_property_set(&mut self, function: Operand, name: &str, value: RValue, ty: Ty, repr: Repr) {
        self.check_function_property_write(name);
        let (value, ty, repr) = self.convert(value, ty, repr, &Ty::Unknown, Repr::F64);
        let value = self.materialise(value, ty, repr);
        let name = Operand::Const(Const::Str(self.intern(name)));
        let call = self.rt_call("ts_function_property_set", vec![function, name, value, Operand::Const(Const::ElemOps(Ty::Unknown))], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(call));
    }

    /// Read a declared field through the value's storage representation.
    /// Calls and optional calls use this same lookup as ordinary field reads.
    pub(in crate::build) fn named_field_value(&mut self, recv: &Operand, base: &Ty, name: &str, span: Span) -> R<Option<(RValue, Ty, Repr)>> {
        if let Ty::Iface(shape) = base.inner()
            && !self.a.shapes[*shape as usize].iface
        {
            let Some((_, field)) = self.a.shapes[*shape as usize].field(name) else { return Ok(None) };
            let held = field.ty.clone();
            return self.member_value(recv.clone(), base, name, &held).map(Some);
        }
        if let Some((rv, t)) = self.function_meta(recv.clone(), base, name) {
            return Ok(Some((rv, t, Repr::F64)));
        }
        if let Ty::Fn(signature) = base.inner() {
            let Some(shape) = signature.properties else {
                if name == "default" && self.graph.unit(self.file).program.source_type.is_javascript() {
                    return Ok(Some((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64)));
                }
                return Ok(None);
            };
            let declared = self.a.shapes[shape as usize].accessor(true, name).map(|(_, sig)| sig.ret.clone());
            let field = self.a.shapes[shape as usize].field(name).map(|(_, field)| field.clone());
            let Some((ty, repr)) = declared.map(|ret| (ret, Repr::F64)).or(field.map(|f| (f.ty, f.repr))) else {
                if name == "default" && self.graph.unit(self.file).program.source_type.is_javascript() {
                    return Ok(Some((RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64)));
                }
                return Ok(None);
            };
            return self.function_property_read_inner(recv.clone(), name, &ty, repr, true).map(Some);
        }
        let field = match base.inner() {
            Ty::Shape(shape) => self.a.shapes[*shape as usize].field(name).map(|(index, field)| (index, FieldOwner::Shape(*shape), field.clone())),
            Ty::Class(class) => self.a.classes.get(class).and_then(|info| info.field(name)).map(|(index, field)| (index, FieldOwner::Class(class.clone()), field.clone())),
            _ => None,
        };
        // A prototype slot, held once per class: fold compile-time singleton
        // literals on factory prototypes directly, else read the global.
        if field.is_none()
            && let Ty::Class(class) = base.inner()
            && let Some((owner, f)) = self.a.proto_slot(class, name)
        {
            if let Some(rv) = self.proto_slot_const(&owner, &f) {
                return Ok(Some((rv, f.ty, f.repr)));
            }
            let g = Analysis::proto_global(&owner, name);
            return Ok(Some((RValue::Load(Place::Global(g)), f.ty, f.repr)));
        }
        // A per-instance prototype (`@@instance_proto`): read dynamically through `map_proto_getter`.
        if field.is_none()
            && let Ty::Class(class) = base.inner()
            && self.a.classes.get(class).is_some_and(|ci| ci.instance_proto.is_some())
        {
            let key = Operand::Const(Const::Str(self.intern(name)));
            let val = self.class_instance_proto_get(recv, class, key)?;
            return Ok(Some((RValue::Use(val), Ty::Unknown, Repr::F64)));
        }
        let Some((index, owner, field)) = field else { return Ok(None) };
        let Some(base) = recv.local() else { return err(self.file, span, "a field read needs its receiver in a local") };
        let place = Place::Field { base, index: index as u32, owner: owner.clone() };
        if let FieldOwner::Class(class) = &owner
            && let Some(at) = self.a.receiver_field(class, name)
        {
            self.receiver_field_value(base, place.clone(), &field.ty, at, name)?;
        }
        Ok(Some((RValue::Load(place), field.ty, field.repr)))
    }

    /// If `owner`'s prototype slot `f` belongs to a `FactorySite` whose
    /// `proto_inits` always initializes it to a compile-time singleton literal,
    /// emit that constant directly instead of loading the mutable global.
    /// Avoiding the global load also lets `SumNew` in `ts.desc.get.*` treat the
    /// result as owned rather than borrowed, eliminating `ts.dup.Unknown` on
    /// persistent literal tags (e.g. `ExitPrimitive._tag`).
    fn proto_slot_const(&mut self, owner: &str, f: &crate::infer::Field) -> Option<RValue> {
        let is_factory_init = self
            .a
            .factory_sites
            .values()
            .any(|s| s.class == owner && s.proto_inits.iter().any(|(n, _)| *n == f.name));
        if !is_factory_init {
            return None;
        }
        match &f.ty {
            Ty::StrLit(s) => Some(RValue::Use(Operand::Const(Const::Str(self.intern(s))))),
            Ty::StrSet(vs) if vs.len() == 1 => {
                Some(RValue::Use(Operand::Const(Const::Str(self.intern(&vs[0])))))
            }
            Ty::BoolLit(b) => Some(RValue::Use(Operand::Const(Const::Bool(*b)))),
            Ty::NumSet(vs) if vs.len() == 1 => {
                let n = vs[0];
                if f.repr == Repr::Int {
                    Some(RValue::Use(Operand::Const(Const::Int(n))))
                } else {
                    Some(RValue::Use(Operand::Const(Const::F64((n as f64).to_bits()))))
                }
            }
            Ty::Null => Some(RValue::Use(Operand::Const(Const::Null))),
            Ty::Undef => Some(RValue::Use(Operand::Const(Const::Undef))),
            _ => None,
        }
    }

    /// The `length` a type has built in, as the integer it is, and `None`
    /// for a type whose `length` would be a member it declares.
    pub(in crate::build) fn own_length(&mut self, o: Operand, base: &Ty) -> Option<RValue> {
        if !crate::ty::has_own_length(base) {
            return None;
        }
        Some(match base {
            // A string's length is in UTF-16 code units, which is only the
            // byte count when it is all ASCII, so the runtime decides.
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => self.rt_call("ts_str_u16_len", vec![o], Ty::Num, Repr::Int),
            Ty::Tuple(items) => RValue::Use(self.tuple_length(&o, items)),
            _ => RValue::Len(o),
        })
    }

    pub(in crate::build) fn builtin_property_value(
        &mut self, o: Operand, base: Ty, m: &'static crate::api::Member,
        ty: &Ty, repr: Repr, span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let what = (m.surface, m.name);
        match m.lower {
            crate::api::Lower::Rt(name, spec) => {
                let Some(rt) = crate::rt::find(name) else {
                    return err(self.file, span, format!("the runtime has no `{name}`"));
                };
                let out = if m.ret_from.is_some() { ty.clone() } else { (m.ret)(&base) };
                let args =
                    self.table_args(spec, &[], 0, Some(&o), Some(&base), span, what, &out)?;
                let out_repr = if rt.ret == "i64" { Repr::Int } else { Repr::F64 };
                let rv = self.rt_call(rt.name, args, out.clone(), out_repr);
                Ok(self.convert(rv, out, out_repr, ty, repr))
            }
            // A property whose answer is settled while compiling, which
            // `SharedArrayBuffer.growable` is: nothing here can make a
            // growable one, so the read is the value. The receiver has
            // already been evaluated, so a side effect in it still
            // happens; what is dropped is only the load.
            crate::api::Lower::Const(l) => {
                let out = if m.ret_from.is_some() { ty.clone() } else { (m.ret)(&base) };
                let got =
                    if matches!(l, crate::api::Lit::Int(_)) { Repr::Int } else { Repr::F64 };
                let c = self.lit(l);
                Ok(self.convert(
                    RValue::Use(Operand::Const(c)),
                    out,
                    got,
                    ty,
                    repr,
                ))
            }
            // A property the compiler builds rather than reads, which
            // `MessageEvent.data` is: the value comes out from under one
            // of three tags and choosing between them is control flow.
            crate::api::Lower::CustomProp(f) => {
                let (rv, got, gr) = f(self, Some((o, base)), span)?;
                Ok(self.convert(rv, got, gr, ty, repr))
            }
            l @ (crate::api::Lower::Todo | crate::api::Lower::Refused(_)) => {
                err(self.file, span, l.unbuilt(what.0, what.1).unwrap())
            }
            _ => {
                err(
                    self.file,
                    span,
                    format!("`{}.{}` needs a lowering the table cannot spell", what.0, what.1),
                )
            }
        }
    }

    /// The record a `String` object's properties live in, where it holds
    /// `prop` and the string surface does not.
    pub(in crate::build) fn string_props_with(&self, prop: &str) -> Option<u32> {
        let layout = self.a.string_props?;
        (prop != "length"
            && crate::api::method(&Ty::Str, prop).is_none()
            && self.a.shapes[layout as usize].field(prop).is_some())
        .then_some(layout)
    }

    /// A property a `string & L` declares, off the record a `String` object
    /// keeps beside its header: absent on a primitive and on an object
    /// nothing was written to.
    fn string_prop_read(&mut self, s: Operand, layout: u32, prop: &str, ty: Ty, repr: Repr, span: Span) -> R<(RValue, Ty, Repr)> {
        let record = Ty::Shape(layout).opt();
        let held = self.rt_call("ts_string_props", vec![s], record.clone(), Repr::F64);
        let held = self.into_temp(held, record.clone(), Repr::F64);
        let out = self.temp(ty.clone(), repr);
        let (absent, present, join) = (self.fresh(), self.fresh(), self.fresh());
        let none = self.is_nullish(held.clone(), &record);
        self.terminate(Term::If { cond: none, then: absent, else_: present });
        self.start(absent);
        let (rv, _, _) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(present);
        let (rv, t, r) = self.member_on_as((held, Ty::Shape(layout), Repr::F64), prop, ty.clone(), repr, None, span)?;
        let (rv, _, _) = self.convert(rv, t, r, &ty, repr);
        self.emit(StmtKind::Assign(Place::Local(out), rv));
        self.terminate(Term::Goto(join));
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    pub(in crate::build) fn member_on(
        &mut self,
        recv: (Operand, Ty, Repr),
        prop: &str,
        node: NodeId,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        if let Ty::Module(dep) = recv.1.inner() {
            if let crate::loader::Dep::Builtin(mod_name) = *dep
                && prop == "@@toStringTag"
                && let Some(tag) = crate::ty::builtin_module_to_string_tag(mod_name)
            {
                let sym = self.intern(tag);
                let want = self.node_ty(node);
                let wr = self.node_repr(node);
                return Ok(self.convert(
                    RValue::Use(Operand::Const(Const::Str(sym))),
                    Ty::Str,
                    Repr::F64,
                    &want,
                    wr,
                ));
            }
            return self.module_property(*dep, prop, span, node);
        }
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        self.member_on_as(recv, prop, ty, repr, Some(node), span)
    }

    fn member_on_as(
        &mut self,
        recv: (Operand, Ty, Repr),
        prop: &str,
        ty: Ty,
        repr: Repr,
        node: Option<NodeId>,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let (o, ot, _or) = recv;
        // Read as the `Function` it is typed, whatever the object keeps under
        // the name: a record answers any key, and this is not one of its own.
        if prop == "constructor"
            && crate::ty::made_by_constructor(ot.inner())
            && matches!(ty.inner(), Ty::Fn(_) | Ty::Unknown | Ty::Any)
            && !self.a.data_member(&ot, prop).is_some_and(|declared| matches!(declared.inner(), Ty::Fn(_)))
            && self.a.declared_field(&ot, prop).is_none()
            && !matches!(ot.inner(), Ty::Class(c) if self.a.classes.get(c).is_some_and(|ci| ci.getters.contains_key(prop)))
        {
            return self.constructor_of(o.clone(), ot.inner(), &ty, repr, span);
        }
        // A literal type is its primitive at run time, so every surface below
        // is the primitive's. Narrowing a sum by `typeof` answers the member,
        // and a member that is a string literal reached here as `"x"` with no
        // arm for it: `p.length` was "not supported yet in the MIR builder" on
        // a value that is a string.
        let base = ot.inner().widen_lits();
        // A class over a runtime value leaves what it does not declare to the
        // value, which is this same pointer.
        let base = crate::infer::Infer::member_receiver(self.a, base, prop);
        if base == Ty::Str
            && let Some(layout) = self.string_props_with(prop)
        {
            return self.string_prop_read(o, layout, prop, ty, repr, span);
        }
        if let Ty::Fn(signature) = &base
            && let Some(class) = crate::infer::class_constructed(signature)
            && self.a.static_member(&class, prop).is_some()
        {
            let of = super::statics::Statics::Value(o.clone(), class);
            if let Some(read) = self.static_get(&of, prop, Some((ty.clone(), repr)), span)? {
                return Ok(read);
            }
        }
        if let Ty::Fn(signature) = &base {
            let declared = signature
                .properties
                .is_some_and(|shape| self.a.shapes[shape as usize].field(prop).is_some());
            if prop == "prototype" || node.is_some_and(|n| self.a.cast_reads.contains(&n)) || declared {
                return self.function_property_read_inner(o, prop, &ty, repr, declared);
            }
        }
        if let Some((rv, t)) = self.function_meta(o.clone(), &base, prop) {
            return Ok(self.convert(rv, t, Repr::F64, &ty, repr));
        }

        if matches!(ot, Ty::Indexed { .. }) && node.is_some_and(|n| self.a.indexed_reads.contains(&n)) {
            let key = Operand::Const(Const::Str(self.intern(prop)));
            let rv = if let Ty::Iface(view) = ot.inner() {
                self.view_index_get(o, *view, key)
            } else {
                let getter = self.property_getter(&ot)?;
                self.user_call(getter, vec![o, key, Operand::Const(Const::Int(1))], Ty::Unknown, Repr::F64)
            };
            return Ok(self.convert(rv, Ty::Unknown, Repr::F64, &ty, repr));
        }
        if matches!(base, Ty::Unknown | Ty::Any) && node.is_some_and(|n| self.a.any_reads.contains(&n)) {
            // A class instance or a layout in the box is asked by its id,
            // which the runtime's read cannot do: `(err as any).message` is
            // the error's message and not `undefined`.
            let declared = (prop == "constructor"
                && self.a.slot_of(&Ty::Unknown, &Ty::Described).is_some())
                || self.a.described.iter().any(|t| {
                    self.described_holds(t, prop)
                        || matches!(t, Ty::Shape(i) if crate::infer::shape_rest_slot(self.a, *i).is_some())
                        || matches!(t, Ty::Class(c) if crate::infer::class_rest_slot(self.a, c).is_some()
                            || self.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some())
                            || self.a.class_order.iter().any(|k| crate::infer::Infer::derives_from(self.a, k, c)
                                && (self.described_holds(&Ty::Class(k.clone()), prop)
                                    || crate::infer::class_rest_slot(self.a, k).is_some()
                                    || self.a.classes.get(k).is_some_and(|ci| ci.instance_proto.is_some()))))
                });
            if declared {
                let (rv, t, r) = self.described_member_read_impl(&o, &Ty::Unknown, prop, DescribedMiss::Runtime)?;
                return Ok(self.convert(rv, t, r, &ty, repr));
            }
            let key = Operand::Const(Const::Str(self.intern(prop)));
            let rv = self.rt_call("ts_unknown_member", vec![o, key], Ty::Unknown, Repr::F64);
            return Ok(self.convert(rv, Ty::Unknown, Repr::F64, &ty, repr));
        }
        if let Ty::Iface(view) = &base
            && node.is_some_and(|n| self.a.cast_reads.contains(&n))
        {
            let (rv, got, r) = self.view_property_get(o, *view, prop);
            return Ok(self.convert(rv, got, r, &ty, repr));
        }

        // An object the addon made, whose member is a call across the
        // boundary: napi-rs declares an accessor for every field of a class,
        // so this cannot be a load at an offset. `lower::napi::member` opens a
        // scope, asks, converts by the declared type and closes it.
        if let Ty::Addon(c) = &base {
            let c = c.clone();
            return crate::build::lower::napi::member(self, o, &c, prop, span);
        }
        // A property the table declares, which is how a `Stats` answers its
        // fourteen numbers and a `FileHandle` its descriptor. The same table
        // the methods come from, so the two halves of a type cannot disagree
        // about which surface they belong to.
        // A computed property the program added: the read is a call to the
        // getter with the receiver as its only argument, which is what a
        // property that is not a field has to be.
        if let Some(sig) = self.a.ext_property(&base, prop, false).cloned() {
            // The receiver crosses as a double where it is a number, which is
            // what the getter was built for and what `_or` may not be.
            let (rv, _, _) =
                self.convert(RValue::Use(o.clone()), base.clone(), _or, &base, Repr::F64);
            let recv = self.materialise(rv, base.clone(), Repr::F64);
            // What the read is worth rather than what the body answers: an
            // `async` getter's body answers a `T` and reading it gives a
            // `Promise<T>`. The checker reads it through the same function.
            let out = crate::infer::extend::accessor_result(&sig);
            let rv = self.user_call(sig.ll_name.clone(), vec![recv], out.clone(), sig.ret_repr);
            return Ok((rv, out, sig.ret_repr));
        }
        if let Some(m) = crate::api::property_on(&base, prop) {
            return self.builtin_property_value(o, base, m, &ty, repr, span);
        }

        if matches!(base, Ty::Controller | Ty::Signal) {
            match prop {
                // One object, two types: reading `.signal` off a controller is
                // the identity, and the only thing it changes is what the type
                // checker will accept next.
                "signal" => return Ok((RValue::Use(o), Ty::Signal, Repr::F64)),
                "aborted" => {
                    let rv = self.rt_call("ts_signal_aborted", vec![o], Ty::Bool, Repr::Int);
                    return Ok(self.convert(rv, Ty::Bool, Repr::Int, &ty, repr));
                }
                "reason" => {
                    let t = Ty::Class("Error".into()).opt();
                    let rv = self.rt_call("ts_signal_reason", vec![o], t.clone(), Repr::F64);
                    return Ok(self.convert(rv, t, Repr::F64, &ty, repr));
                }
                _ => return err(self.file, span, format!("`{base}` has no property `{prop}`")),
            }
        }

        if prop == "size" && matches!(base, Ty::Map(..) | Ty::Set(_)) {
            let rv = self.rt_call("ts_map_size", vec![o], Ty::Num, Repr::F64);
            return Ok(self.convert(rv, Ty::Num, Repr::F64, &ty, repr));
        }

        // Only where the type has a length of its own. A class or an object
        // may declare a `length` of its own and it is an ordinary field or
        // getter, so this arm answers for the types that have one built in and
        // falls through for everything else; matching the name first made
        // `class Box { get length() { ... } }` an error naming the MIR
        // builder, which is not where the property was.
        if prop == "length"
            && let Some(rv) = self.own_length(o.clone(), &base)
        {
            return Ok(self.convert(rv, Ty::Num, Repr::Int, &ty, repr));
        }

        // Before it narrows, the only thing readable off a union is its
        // discriminant, and that comes from the tag rather than from a field:
        // the members are laid out separately, so the field has no shared
        // offset. Interning the literals here is what puts them in the string
        // table for the constant the emitter indexes.
        if let Ty::Union(u) = &base {
            let info = self.a.unions[*u as usize].clone();
            // A field every member declares at one type: the offsets differ,
            // so this is a switch over the tag the object already carries and
            // one read per arm. What comes out is the same type whichever ran,
            // which is what checking established before it got here.
            if prop != info.tag {
                let rv = self.union_field(&o, *u, prop, &ty, repr, span)?;
                return Ok((rv, ty, repr));
            }
            // A whole-number discriminant is not in the string table, so the
            // read is the member's own literal picked by which member it is.
            // The layout in the header is what says that, exactly as it does
            // for a string tag; only the value written out differs.
            if info.numeric {
                let idx = self.into_temp(RValue::UnionIndex(o), Ty::Num, Repr::Int);
                let out = self.temp(Ty::Num, Repr::Int);
                let join = self.fresh();
                let mut arms: Vec<(Const, BlockId)> = Vec::new();
                let mut bodies: Vec<(BlockId, i64)> = Vec::new();
                for (lit, owner) in &info.members {
                    let Ok(v) = lit.parse::<i64>() else { continue };
                    let Some(id) = self.a.layout_id(owner) else { continue };
                    let b = self.fresh();
                    arms.push((Const::Int(i64::from(id)), b));
                    bodies.push((b, v));
                }
                self.alias_arms(*u, &mut arms);
                let default = self.fresh();
                self.terminate(Term::Switch { scrutinee: idx, arms, default });
                for (b, v) in bodies {
                    self.start(b);
                    self.emit(StmtKind::Assign(
                        Place::Local(out),
                        RValue::Use(Operand::Const(Const::Int(v))),
                    ));
                    self.terminate(Term::Goto(join));
                }
                // Every tag in the header was written by a value of this
                // union, so the default cannot be reached; it answers zero
                // rather than trapping, which is what an unreachable arm has
                // to do to stay well formed.
                self.start(default);
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Int(0))),
                ));
                self.terminate(Term::Goto(join));
                self.start(join);
                let rv = RValue::Use(Operand::Copy(Place::Local(out)));
                return Ok(self.convert(rv, Ty::Num, Repr::Int, &ty, repr));
            }
            for (lit, _) in &info.members {
                self.intern(lit);
            }
            let rv = RValue::UnionTag { value: o, union: *u };
            return Ok(self.convert(rv, Ty::Str, Repr::F64, &ty, repr));
        }

        // A member every one of a sum's members answers: the cell carries the
        // tag, so this is a switch over it and each arm reads the member it
        // untagged to. What comes out is one type, which is what checking
        // established before it got here.
        if matches!(base, Ty::Sum(_)) {
            if node.is_some_and(|n| self.a.described_reads.contains(&n)) {
                let (brv, bt, br) = self.convert(RValue::Use(o), ot, _or, &Ty::Unknown, Repr::F64);
                let boxed = self.materialise(brv, bt, br);
                let key = Operand::Const(Const::Str(self.intern(prop)));
                let getter = self.property_getter(&Ty::Unknown)?;
                let rv = self.user_call(
                    getter,
                    vec![boxed, key, Operand::Const(Const::Int(1))],
                    Ty::Unknown,
                    Repr::F64,
                );
                return Ok(self.convert(rv, Ty::Unknown, Repr::F64, &ty, repr));
            }
            let want = ty.clone();
            let subject = o.clone();
            return self.dispatch_members(o, &base, ty, repr, span, |b, value, member| {
                // A described box answers from the type it holds: a class or
                // a layout that declares the member, and `undefined` from any
                // other, which is node's read of a property an object lacks.
                if member == Ty::Described {
                    return b.described_member_read_impl(&subject, &base, prop, DescribedMiss::Undefined);
                }
                // `typeof x.a === "number"` types this read as what survived
                // it and leaves `x` every member it was, so a member it ruled
                // out still has an arm. That arm never runs, and its field is
                // not a value the result can hold, so it answers what the
                // default does rather than a conversion there is none of.
                if b.field_ty(&member, prop).is_some_and(|held| b.ruled_out(&held, &want)) {
                    return Ok((RValue::Use(zero_of(&want, repr)), want.clone(), repr));
                }
                // In JS units, a property present on only some arms of a union
                // reads `undefined` (or zero when coerced to a non-optional
                // value such as a truthiness check) on arms that do not declare it.
                if !b.described_holds(&member, prop)
                    && !matches!(member, Ty::Iface(_) | Ty::Dict(_) | Ty::Any | Ty::Unknown | Ty::Described)
                    && !matches!(&member, Ty::Class(c) if crate::infer::class_rest_slot(b.a, c).is_some()
                        || b.a.classes.get(c).is_some_and(|ci| ci.instance_proto.is_some()))
                    && !matches!(&member, Ty::Shape(s) if b.may_hold_rest(*s))
                {
                    if want.is_opt() || matches!(want.inner(), Ty::Unknown | Ty::Any | Ty::Undef) {
                        return Ok(b.convert(
                            RValue::Use(Operand::Const(Const::Undef)),
                            Ty::Undef,
                            Repr::F64,
                            &want,
                            repr,
                        ));
                    }
                    if b.graph.unit(b.file).program.source_type.is_javascript() {
                        return Ok((RValue::Use(zero_of(&want, repr)), want.clone(), repr));
                    }
                }
                b.member_on_as((value, member, Repr::F64), prop, want.clone(), repr, node, span)
            });
        }

        if let Ty::Shape(idx) = &base {
            let Some(shape) = self.a.shapes.get(*idx as usize).cloned() else {
                return err(self.file, span, "unknown object layout");
            };
            let Some(index) = shape.fields.iter().position(|f| f.name == prop) else {
                if self.may_hold_rest(*idx) {
                    let key = Operand::Const(Const::Str(self.intern(prop)));
                    let val = self.rest_value(&o, *idx, key)?;
                    return Ok(self.convert(RValue::Use(val), Ty::Unknown, Repr::F64, &ty, repr));
                }
                if node.is_some_and(|n| self.a.cast_reads.contains(&n))
                    || self.graph.unit(self.file).program.source_type.is_javascript()
                {
                    if ty.is_opt() || matches!(ty.inner(), Ty::Unknown | Ty::Any | Ty::Undef) {
                        return Ok(self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr));
                    }
                    return Ok((RValue::Use(zero_of(&ty, repr)), ty, repr));
                }
                return err(self.file, span, format!("this object has no field `{prop}`"));
            };
            let Some(l) = o.local() else {
                return err(self.file, span, "this field access is not supported yet in the MIR builder");
            };
            let place =
                Place::Field { base: l, index: index as u32, owner: FieldOwner::Shape(*idx) };
            let f = shape.fields[index].clone();
            return Ok(self.convert(RValue::Load(place), f.ty, f.repr, &ty, repr));
        }
        // A data member of a witness is read through its table: the entry
        // loads the member off whatever layout the witness carries, which is
        // what lets a method's `this` be any object it was copied into.
        if let Ty::Iface(idx) = &base {
            let Some(shape) = self.a.shapes.get(*idx as usize).cloned() else {
                return err(self.file, span, "unknown object layout");
            };
            let Some(index) = shape.fields.iter().position(|f| f.name == prop) else {
                if node.is_some_and(|n| self.a.cast_reads.contains(&n))
                    || self.graph.unit(self.file).program.source_type.is_javascript()
                {
                    let (rv, got, gr) = self.view_property_get(o, *idx, prop);
                    return Ok(self.convert(rv, got, gr, &ty, repr));
                }
                return err(self.file, span, format!("this object has no field `{prop}`"));
            };
            let f = shape.fields[index].clone();
            let rv = self.closure_call(
                Callee::Bound { witness: o, view: *idx, slot: shape.witness_get_slot(index) },
                Vec::new(),
                0,
                f.ty.clone(),
                Repr::F64,
            );
            return Ok(self.convert(rv, f.ty, Repr::F64, &ty, repr));
        }
        if let Ty::Class(name) = &base {
            let Some(info) = self.a.classes.get(name) else {
                return err(self.file, span, format!("unknown class `{name}`"));
            };
            if let Some(g) = info.getters.get(prop).cloned() {
                let own_override = self
                    .a
                    .getter_own_defines
                    .get(&(name.clone(), prop.to_string()))
                    .cloned()
                    .or_else(|| {
                        self.a.getter_own_defines.iter().find_map(|((c, p), gty)| {
                            (p == prop
                                && (crate::infer::Infer::derives_from(self.a, name, c)
                                    || crate::infer::Infer::derives_from(self.a, c, name)))
                            .then(|| gty.clone())
                        })
                    });
                if let Some(gty) = own_override {
                    let out = self.temp(ty.clone(), repr);
                    let key = Operand::Const(Const::Str(self.intern(prop)));
                    let cached = self.rt_call(
                        "ts_error_get_prop",
                        vec![o.clone(), key],
                        Ty::Unknown,
                        Repr::F64,
                    );
                    let cached = self.into_temp(cached, Ty::Unknown, Repr::F64);
                    let hit = self.into_temp(
                        RValue::Binary(BinOp::Ne, cached.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (hit_bb, miss_bb, join_bb) = (self.fresh(), self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: hit, then: hit_bb, else_: miss_bb });
                    self.start(hit_bb);
                    let (urv, ut, ur) = self.convert(RValue::Use(cached), Ty::Unknown, Repr::F64, &gty, Repr::F64);
                    let (crv, _, _) = self.convert(urv, ut, ur, &ty, repr);
                    self.emit(StmtKind::Assign(Place::Local(out), crv));
                    self.terminate(Term::Goto(join_bb));
                    self.start(miss_bb);
                    let member = crate::infer::VSlot::Get(prop.to_string());
                    let rv = match self.virtual_slot(name, &member) {
                        Some(slot) => self.call_with(
                            Callee::Virtual { recv: o.clone(), class: name.clone(), slot },
                            vec![o],
                            g.ret.clone(),
                            g.ret_repr,
                        ),
                        None => {
                            let sym = self
                                .exact_impl(name, &member)
                                .unwrap_or_else(|| g.ll_name.clone());
                            self.user_call(sym, vec![o], g.ret.clone(), g.ret_repr)
                        }
                    };
                    let (crv, _, _) = self.convert(rv, g.ret, g.ret_repr, &ty, repr);
                    self.emit(StmtKind::Assign(Place::Local(out), crv));
                    self.terminate(Term::Goto(join_bb));
                    self.start(join_bb);
                    return Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr));
                }
                // A getter is as replaceable as a method, so it dispatches
                // like one: `const a: A = new B()` reading `a.v` has to reach
                // `B`'s. This was a direct call to whatever the static type
                // declared, which answered the base's value for every
                // overridden accessor in the program.
                let member = crate::infer::VSlot::Get(prop.to_string());
                // The receiver is both what the vtable is read from and the
                // accessor's own first argument, which is how a method call
                // passes it too.
                let rv = match self.virtual_slot(name, &member) {
                    Some(slot) => self.call_with(
                        Callee::Virtual { recv: o.clone(), class: name.clone(), slot },
                        vec![o],
                        g.ret.clone(),
                        g.ret_repr,
                    ),
                    None => {
                        let sym =
                            self.exact_impl(name, &member).unwrap_or_else(|| g.ll_name.clone());
                        self.user_call(sym, vec![o], g.ret.clone(), g.ret_repr)
                    }
                };
                return Ok(self.convert(rv, g.ret, g.ret_repr, &ty, repr));
            }
            let Some(index) = info.fields.iter().position(|f| f.name == prop) else {
                if let Some((owner, f)) = self.a.proto_slot(name, prop) {
                    if let Some(rv) = self.proto_slot_const(&owner, &f) {
                        return Ok(self.convert(rv, f.ty, f.repr, &ty, repr));
                    }
                    let g = Analysis::proto_global(&owner, prop);
                    return Ok(self.convert(RValue::Load(Place::Global(g)), f.ty, f.repr, &ty, repr));
                }
                // A method read as a value, which is how a view the class was
                // cast to reads one: looked up on this object and called later
                // with no receiver.
                if info.own_slot(prop).is_some() || info.methods.contains_key(prop) {
                    return self.class_method_value(name, prop, o, &ty, repr, span, MethodThis::Detached);
                }
                // An `open` class reading an undeclared property `obj.extra`:
                // look up in its `class_rest_slot` overflow record, falling
                // back to `@@instance_proto` when present.
                let has_rest = crate::infer::class_rest_slot(self.a, name).is_some();
                let has_ip = info.instance_proto.is_some();
                if has_rest && has_ip {
                    let key = Operand::Const(Const::Str(self.intern(prop)));
                    let in_rest = self.class_rest_has(&o, name, key.clone())?;
                    let (rest_bb, proto_bb, join_bb) = (self.fresh(), self.fresh(), self.fresh());
                    let res = self.temp(Ty::Unknown, Repr::F64);
                    self.terminate(Term::If { cond: in_rest, then: rest_bb, else_: proto_bb });
                    self.start(rest_bb);
                    let rv = self.class_rest_get(&o, name, key.clone())?;
                    self.emit(StmtKind::Assign(Place::Local(res), RValue::Use(rv)));
                    self.terminate(Term::Goto(join_bb));
                    self.start(proto_bb);
                    let pv = self.class_instance_proto_get(&o, name, key)?;
                    self.emit(StmtKind::Assign(Place::Local(res), RValue::Use(pv)));
                    self.terminate(Term::Goto(join_bb));
                    self.start(join_bb);
                    return Ok(self.convert(RValue::Use(Operand::Copy(Place::Local(res))), Ty::Unknown, Repr::F64, &ty, repr));
                }
                if has_rest {
                    let key = Operand::Const(Const::Str(self.intern(prop)));
                    let val = self.class_rest_get(&o, name, key)?;
                    return Ok(self.convert(RValue::Use(val), Ty::Unknown, Repr::F64, &ty, repr));
                }
                if has_ip {
                    let key = Operand::Const(Const::Str(self.intern(prop)));
                    let val = self.class_instance_proto_get(&o, name, key)?;
                    return Ok(self.convert(RValue::Use(val), Ty::Unknown, Repr::F64, &ty, repr));
                }
                // A member neither this class nor any under it has, read
                // through a view that declares it optional: `undefined` for
                // every instance the value can be.
                if let Some(under) = self.a.member_under(name, prop) {
                    return err(self.file, span, format!(
                        "`{prop}` read off a `{name}` is `{under}`'s where the value is one and absent otherwise, which needs a test of the class"));
                }
                return Ok(self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr));
            };
            let Some(l) = o.local() else {
                return err(self.file, span, "this field access is not supported yet in the MIR builder");
            };
            let place = Place::Field {
                base: l,
                index: index as u32,
                owner: FieldOwner::Class(name.clone()),
            };
            let f = info.fields[index].clone();
            if let Some(at) = self.a.receiver_field(name, prop) {
                self.receiver_field_value(l, place.clone(), &f.ty, at, prop)?;
            }
            return Ok(self.convert(RValue::Load(place), f.ty, f.repr, &ty, repr));
        }
        // `d.name` on a record is `d["name"]`, reached here through a
        // chain rather than as a member written bare.
        if let Ty::Dict(v) = &base {
            let v = (**v).clone();
            let i = self.intern(prop);
            let want = v.clone().opt();
            let got = self.dict_get(o, Operand::Const(Const::Str(i)), &v, want.clone(), Repr::F64);
            return Ok(self.dict_read_as(got, &v, want, &ty, repr));
        }
        // A member the builtin has neither as a property nor as a method,
        // which a view the value was cast to declares optional: `undefined`,
        // as it is on the page.
        if crate::api::property_on(&base, prop).is_none() && crate::api::method(&base, prop).is_none() {
            return Ok(self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr));
        }
        err(self.file, span, format!("reading `{prop}` off {base} is not supported yet in the MIR builder"))
    }

    /// `E[n]` where the values are not `0..n`: the name is a constant where
    /// the index is one, and otherwise the last member holding the value, found
    /// by comparing. A value no member holds is `undefined` in JavaScript and a
    /// `string` to the checker, as it is to `tsc`, so it stops the program the
    /// way the array form's index out of range does.
    fn enum_reverse(
        &mut self,
        e: &str,
        info: &crate::infer::EnumInfo,
        m: &'a ComputedMemberExpression<'a>,
    ) -> R<(RValue, Ty, Repr)> {
        use crate::infer::EnumVal;
        let written = match m.expression.without_parentheses() {
            Expression::NumericLiteral(n) => Some(n.value),
            Expression::StaticMemberExpression(at) => self
                .enum_value(&at.object)
                .and_then(|of| self.a.enums[&of].value(at.property.name.as_str()).cloned())
                .and_then(|v| match v {
                    EnumVal::Num(x) => Some(x),
                    EnumVal::Str(_) => None,
                }),
            _ => None,
        };
        if let Some(value) = written {
            let Some(name) = info.name_of(value) else {
                return err(self.file, m.span, format!("`{e}` has no member whose value is {value}"));
            };
            let i = self.intern(name);
            return Ok((RValue::Use(Operand::Const(Const::Str(i))), Ty::Str, Repr::F64));
        }
        let (rv, t, r) = self.expr_as(&m.expression, &Ty::Num, Repr::F64)?;
        let index = self.materialise(rv, t, r);
        let out = self.temp(Ty::Str, Repr::F64);
        let join = self.fresh();
        let mut seen: Vec<f64> = Vec::new();
        for (name, value) in info.members.iter().rev() {
            let EnumVal::Num(x) = value else { continue };
            if seen.contains(x) {
                continue;
            }
            seen.push(*x);
            let same = self.into_temp(
                RValue::Binary(BinOp::Eq, index.clone(), Operand::Const(Const::F64(x.to_bits()))),
                Ty::Bool,
                Repr::Int,
            );
            let (hit, next) = (self.fresh(), self.fresh());
            self.terminate(Term::If { cond: same, then: hit, else_: next });
            self.start(hit);
            let i = self.intern(name);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Str(i)))));
            self.terminate(Term::Goto(join));
            self.start(next);
        }
        let stop = self.rt_call("ts_enum_missing", vec![index], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(stop));
        self.terminate(Term::Unreachable);
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Str, Repr::F64))
    }

    /// `Object.keys(E)`, `Object.values(E)` and `Object.entries(E)`, which are
    /// constants: `EnumInfo::object_entries` is the object they would read.
    pub(in crate::build) fn enum_object_list(&mut self, of: &str, which: &str, node: NodeId) -> R<(RValue, Ty, Repr)> {
        let ty = self.node_ty(node);
        let Ty::Array(elem) = ty.inner().clone() else {
            return err(self.file, Span::default(), "an enum's keys and values are arrays");
        };
        let elem = Arc::unwrap_or_clone(elem);
        let elem_repr = self.elem_r(&elem);
        let entries = self.a.enums[of].object_entries();
        let mut items = Vec::new();
        for (key, value) in &entries {
            let name = Operand::Const(Const::Str(self.intern(key)));
            let item = match (which, &elem) {
                ("keys", _) => name,
                (_, Ty::Tuple(parts)) => {
                    let held = parts.get(1).cloned().unwrap_or(Ty::Str);
                    let (rv, vt, vr) = self.enum_const(value);
                    let (rv, _, _) = self.convert(rv, vt, vr, &held, Repr::F64);
                    let value = self.into_temp(rv, held, Repr::F64);
                    let shape = self.a.tuple_shape[parts.as_slice()];
                    let pair = RValue::Tuple { shape, items: vec![name, value], length: Operand::Const(Const::Int(2)), on_stack: false };
                    self.into_temp(pair, elem.clone(), Repr::F64)
                }
                _ => {
                    let (rv, vt, vr) = self.enum_const(value);
                    let (rv, _, _) = self.convert(rv, vt, vr, &elem, elem_repr);
                    self.into_temp(rv, elem.clone(), elem_repr)
                }
            };
            items.push(item);
        }
        let repr = self.node_repr(node);
        Ok((RValue::Array { elem, elem_repr, items, on_stack: false }, ty, repr))
    }

    /// Cached direct module-global slot for a constant-key `globalThis[K]` /
    /// `global[K]` access when `globalThis` never escapes dynamically.
    pub(in crate::build) fn global_const_slot_for(
        &self,
        m: &ComputedMemberExpression<'a>,
    ) -> Option<&String> {
        if self.a.global_record_dynamic {
            return None;
        }
        let (root, _) = crate::loader::global_object(&m.object)?;
        if self.sym_of_ref(root).is_some() {
            return None;
        }
        let key = self.a.global_const_key_nodes.get(&m.node_id())?;
        self.a.global_const_slots.get(key)
    }

    fn global_const_slot_read(
        &mut self,
        m: &'a ComputedMemberExpression<'a>,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let Some(slot) = self.global_const_slot_for(m).cloned() else {
            return Ok(None);
        };
        if !matches!(
            m.expression.without_parentheses(),
            Expression::StringLiteral(_) | Expression::Identifier(_)
        ) {
            let (krv, kt, kr) = self.expr(&m.expression)?;
            self.materialise(krv, kt, kr);
        }
        let want = self.node_ty(m.node_id());
        let wr = self.node_repr(m.node_id());
        Ok(Some(self.convert(
            RValue::Load(Place::Global(slot)),
            Ty::Unknown,
            Repr::F64,
            &want,
            wr,
        )))
    }

    pub(in crate::build) fn computed_member(&mut self, m: &'a ComputedMemberExpression<'a>) -> R<(RValue, Ty, Repr)> {
        if let Some(got) = self.global_const_slot_read(m)? {
            return Ok(got);
        }
        if let Some(name) = self.a.function_any_keys.get(&m.node_id()).cloned() {
            let function = self.closure_under_any(&m.object)?;
            return Ok(self.function_property_get(function, &name, &Ty::Unknown, Repr::F64));
        }
        if let Some((surface, names, exhaustive)) = self.a.namespace_index.get(&m.node_id()).cloned() {
            return self.namespace_index(m, surface, &names, exhaustive);
        }
        if let Some(surface) = self.prototype_surface_of(&m.object) {
            let key = if let Some(sym) = crate::infer::well_known_symbol_of(m.expression.without_parentheses()) {
                Some(sym.to_string())
            } else {
                self.evaluated_index_key(&m.expression)?
            };
            if let Some(name) = key
                && let Some(member) = crate::api::find(surface, &name).filter(|m| m.has_value())
            {
                return self.api_as_value(member, m.span);
            }
        }
        if let Some(e) = self.enum_value(&m.object) {
            let info = self.a.enums[&e].clone();
            if let Expression::StringLiteral(name) = &m.expression {
                let Some(v) = info.value(name.value.as_str()).cloned() else {
                    return err(self.file, m.span, format!("`{e}` has no member `{}`", name.value));
                };
                return Ok(self.enum_const(&v));
            }
            // `E[n]` is the reverse lookup, which is a constant array of the
            // member names indexed by their values where those run from zero,
            // and a test a value otherwise.
            let Some(names) = info.dense_names() else {
                return self.enum_reverse(&e, &info, m);
            };
            let items: Vec<Operand> = names
                .iter()
                .map(|n| {
                    let i = self.intern(n);
                    Operand::Const(Const::Str(i))
                })
                .collect();
            let arr_ty = Ty::Array(Arc::new(Ty::Str));
            let table = self.into_temp(
                RValue::Array { elem: Ty::Str, elem_repr: Repr::F64, items, on_stack: false },
                arr_ty.clone(),
                Repr::F64,
            );
            return self.index_on(
                (table, arr_ty, Repr::F64),
                &m.expression,
                m.node_id(),
                m.span,
            );
        }
        // `(x as any)[k]` read through the cast, which the checker decided
        // is the member `x` has under `k`: the cast is not evaluated, the
        // value being `x`'s the whole time.
        let object = self.property_receiver(&m.object, m.node_id());
        if let Some(prop) = match self.a.index_plan(self.scope, m.expression.node_id()) {
            Some(crate::infer::IndexKey::Named(key)) => Some(key.clone()),
            _ => None,
        } {
            let want = self.node_ty(m.node_id());
            let wr = self.node_repr(m.node_id());
            if let Some(read) = self.member_through_shape_assertion(
                object,
                &prop,
                Some(&m.expression),
                &want,
                wr,
            )? {
                return Ok(read);
            }
            if let Some(read) = self.member_through_narrowed_union_prop(
                object,
                &prop,
                Some(&m.expression),
                m.node_id(),
                (&want, wr),
                m.span,
            )? {
                return Ok(read);
            }
        }
        if let Some(&(file, decl_node)) = self.a.instanceof_generic.get(&(self.scope, m.node_id())) {
            let want = self.node_ty(m.node_id());
            let want_repr = self.node_repr(m.node_id());
            return self.generic_class_has_instance(file, decl_node, &want, want_repr);
        }
        let (orv, ot, or_) = self.expr(object)?;
        let o = self.materialise(orv, ot.clone(), or_);
        self.index_on((o, ot, or_), &m.expression, m.node_id(), m.span)
    }

    fn index_on(
        &mut self,
        recv: (Operand, Ty, Repr),
        index: &'a Expression<'a>,
        node: NodeId,
        span: Span,
    ) -> R<(RValue, Ty, Repr)> {
        let (o, ot, _or) = recv;
        if *ot.inner() == Ty::Never {
            return Ok((RValue::Use(Operand::Const(Const::Undef)), Ty::Never, Repr::F64));
        }
        let impure = self.rest_impure(std::iter::once(Some(index)));
        let o = self.snapshot(o, &ot, _or, impure);
        let ty = self.node_ty(node);
        let repr = self.node_repr(node);
        // Built-in well-known `Symbol.*` properties and methods on primitive
        // and built-in instance types (`[Symbol.toStringTag]`, `[Symbol.dispose]`,
        // `[Symbol.asyncDispose]`, `[Symbol.toPrimitive]`, and `RegExp`'s
        // `[Symbol.match/matchAll/replace/search/split]`).
        if let Some(sym) = well_known_symbol_prop(index)
            && let Some(done) = self.builtin_symbol_member((o.clone(), ot.clone(), _or), sym, &ty, repr, span)?
        {
            return Ok(done);
        }
        // `gen[Symbol.iterator]` / `iter[Symbol.iterator]`: generators and
        // iterators are their own iterables (`function() { return this }`).
        if matches!(ot.inner(), Ty::Gen(..) | Ty::Iter(_))
            && (crate::infer::well_known_symbol_of(index.without_parentheses()) == Some("@@iterator")
                || matches!(
                    self.a.index_plan(self.scope, index.node_id()),
                    Some(crate::infer::IndexKey::Named(k)) if k == "@@iterator"
                ))
        {
            if crate::infer::well_known_symbol_of(index.without_parentheses()).is_none() {
                let (krv, kt, kr) = self.expr(index)?;
                self.materialise(krv, kt, kr);
            }
            let iter_ty = ot.inner().clone();
            let (recv_rv, _, _) = self.convert(RValue::Use(o), ot, _or, &iter_ty, Repr::F64);
            let captured = self.materialise(recv_rv, iter_ty.clone(), Repr::F64);
            let env_shape = self.envs.len() as u32;
            self.envs.push(vec![crate::mir::EnvSlot {
                ll: "ptr",
                ty: iter_ty.clone(),
                cell: false,
            }]);
            let fn_ty = crate::ty::FnTy::new(Vec::new(), iter_ty.clone());
            let func = format!("ts.iter.self.{env_shape}");
            self.record_fn_meta(&func, "[Symbol.iterator]", 0, crate::build::FnKind::Plain, None);
            let saved = self.swap_out();
            let (env, _, _) = self.start_adapter_body(&func, &fn_ty, Ty::Undef, Some(env_shape));
            let load = RValue::Load(Place::Field {
                base: env,
                index: 0,
                owner: FieldOwner::Env(env_shape),
            });
            let body = self.finish_adapter_body(load, iter_ty.clone(), Repr::F64, &fn_ty.ret);
            self.swap_in(saved);
            self.extra.push(body);
            let closure = RValue::Closure {
                func,
                env: vec![captured],
                env_shape,
                kind: ClosureKind::Fresh,
                function_kind: crate::ty::FunctionKind::NonConstructor,
            };
            let made_ty = Ty::Fn(Arc::new(fn_ty));
            return Ok(self.convert(closure, made_ty, Repr::F64, &ty, repr));
        }
        if matches!(ot, Ty::Indexed { .. }) {
            let declared = match self.a.index_plan(self.scope, index.node_id()) {
                Some(crate::infer::IndexKey::Named(name)) => self.a.data_member(ot.inner(), name).is_some(),
                Some(crate::infer::IndexKey::Set(_) | crate::infer::IndexKey::Fields(_)) => true,
                None => false,
            };
            if !declared {
                let (rv, kt, kr) = self.expr(index)?;
                let key = self.materialise(rv, kt.clone(), kr);
                let key = self.to_string_op(key, &kt, kr, index.span())?;
                let rv = if let Ty::Iface(view) = ot.inner() {
                    self.view_index_get(o, *view, key)
                } else {
                    let getter = self.property_getter(&ot)?;
                    self.user_call(getter, vec![o, key, Operand::Const(Const::Int(1))], Ty::Unknown, Repr::F64)
                };
                return Ok(self.convert(rv, Ty::Unknown, Repr::F64, &ty, repr));
            }
        }
        // Dynamic index read `obj[k]` on an `open` or `instance_proto` class:
        // dispatch through `property_getter`.
        if let Ty::Class(cname) = ot.inner()
            && (crate::infer::class_rest_slot(self.a, cname).is_some()
                || self.a.classes.get(cname).is_some_and(|ci| ci.instance_proto.is_some()))
        {
            let declared = match self.a.index_plan(self.scope, index.node_id()) {
                Some(crate::infer::IndexKey::Named(name)) => self.a.data_member(ot.inner(), name).is_some(),
                Some(crate::infer::IndexKey::Set(_) | crate::infer::IndexKey::Fields(_)) => true,
                None => false,
            };
            if !declared {
                let (rv, kt, kr) = self.expr(index)?;
                let key = self.materialise(rv, kt.clone(), kr);
                let key = self.to_string_op(key, &kt, kr, index.span())?;
                let getter = self.property_getter(&ot)?;
                let rv = self.user_call(getter, vec![o, key, Operand::Const(Const::Int(1))], Ty::Unknown, Repr::F64);
                return Ok(self.convert(rv, Ty::Unknown, Repr::F64, &ty, repr));
            }
        }
        // A union of typed arrays (e.g. `Uint8ClampedArray | Float16Array` for
        // `ImageData.data`): evaluate the index expression once, then switch on
        // the sum tag to load from the active typed array at its native width.
        if let Ty::Sum(u) = ot.inner()
            && crate::ty::typed_array_union_elem(&self.a.sums[*u as usize].members).is_some()
        {
            let of = ot.inner().clone();
            let members = self.a.sums[*u as usize].members.clone();
            let (irv, it, ir) = self.expr(index)?;
            let num = it.is_num();
            let raw_idx = self.materialise(irv, it, ir);
            let whole = (ir == Repr::F64 && num).then(|| raw_idx.clone());
            let idx = self.to_int(raw_idx);
            let out = self.temp(ty.clone(), repr);
            let join = self.fresh();
            let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
            let mut arms: Vec<(Const, BlockId)> = Vec::new();
            let mut plan: Vec<(BlockId, Ty, Option<crate::ty::Prim>)> = Vec::new();
            for m in &members {
                let prim = match m {
                    Ty::TypedArray(p) => Some(*p),
                    Ty::Array(_) => None,
                    _ => continue,
                };
                let Some((_, t)) = self.a.slot_of(&of, m) else { continue };
                let b = self.fresh();
                arms.push((Const::Int(i64::from(t)), b));
                plan.push((b, m.clone(), prim));
            }
            let default = self.fresh();
            self.terminate(Term::Switch { scrutinee: tag, arms, default });
            let checked_opt = ty.is_opt() || matches!(ty, Ty::Unknown | Ty::Any);
            for (b, m, prim) in plan {
                self.start(b);
                let arr_elem = match &m {
                    Ty::Array(e) => Some((**e).clone()),
                    _ => None,
                };
                let read = self.sum_get(&of, &m, o.clone());
                let held = self.into_temp(read, m, Repr::F64);
                let base = held.local().expect("`into_temp` answers a local");
                if !checked_opt || self.proved_in_range(node) {
                    self.bounds_check(held, idx.clone(), node, whole.clone());
                    let load = RValue::Load(Place::Index { base, index: Box::new(idx.clone()) });
                    let (load, elem_ty, er) = match prim {
                        Some(p) => self.elem_after_load(p, load),
                        None => {
                            let et = arr_elem.clone().expect("array arm");
                            let er = self.elem_r(&et);
                            (load, et, er)
                        }
                    };
                    let (rv, t, r) = self.convert(load, elem_ty, er, &ty, repr);
                    let v = self.materialise(rv, t, r);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
                    self.terminate(Term::Goto(join));
                    continue;
                }
                let len = self.into_temp(RValue::Len(held), Ty::Num, Repr::Int);
                let below = self.into_temp(
                    RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let above = self.into_temp(
                    RValue::Binary(BinOp::Lt, idx.clone(), len),
                    Ty::Bool,
                    Repr::Int,
                );
                let mut in_range =
                    self.into_temp(RValue::Binary(BinOp::BitAnd, below, above), Ty::Bool, Repr::Int);
                if let Some(w) = whole.clone() {
                    let ok = self.integral(w, Repr::F64);
                    in_range = self.into_temp(
                        RValue::Binary(BinOp::BitAnd, in_range, ok),
                        Ty::Bool,
                        Repr::Int,
                    );
                }
                let have = self.fresh();
                let missing = self.fresh();
                self.terminate(Term::If { cond: in_range, then: have, else_: missing });
                self.start(have);
                let load = RValue::Load(Place::Index { base, index: Box::new(idx.clone()) });
                let (load, elem_ty, er) = match prim {
                    Some(p) => self.elem_after_load(p, load),
                    None => {
                        let et = arr_elem.expect("array arm");
                        let er = self.elem_r(&et);
                        (load, et, er)
                    }
                };
                let (rv, t, r) = self.convert(load, elem_ty, er, &ty, repr);
                let v = self.materialise(rv, t, r);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
                self.terminate(Term::Goto(join));
                self.start(missing);
                let (rv, t, r) = self.convert(
                    RValue::Use(Operand::Const(Const::Undef)),
                    Ty::Undef,
                    Repr::F64,
                    &ty,
                    repr,
                );
                let v = self.materialise(rv, t, r);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
                self.terminate(Term::Goto(join));
            }
            self.start(default);
            let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(invalid));
            self.terminate(Term::Unreachable);
            self.start(join);
            return Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr));
        }
        // A union of sequences that disagree about the element: a switch over
        // the tag, each arm reading its member at that member's own type and
        // converting to the union the read was typed as.
        if let Ty::Sum(u) = ot.inner()
            && crate::ty::plain_index(index)
            && crate::ty::sequence_union(&self.a.sums[*u as usize].members)
        {
            let of = ot.inner().clone();
            let members = self.a.sums[*u as usize].members.clone();
            let out = self.temp(ty.clone(), repr);
            let join = self.fresh();
            let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
            let mut arms: Vec<(Const, BlockId)> = Vec::new();
            let mut plan: Vec<(BlockId, Ty)> = Vec::new();
            for m in &members {
                let Some((_, t)) = self.a.slot_of(&of, m) else { continue };
                let b = self.fresh();
                arms.push((Const::Int(i64::from(t)), b));
                plan.push((b, m.clone()));
            }
            let default = self.fresh();
            self.terminate(Term::Switch { scrutinee: tag, arms, default });
            for (b, m) in plan {
                self.start(b);
                if let (Ty::Tuple(items), Expression::NumericLiteral(n)) = (&m, index.without_parentheses())
                    && n.value as usize >= items.len()
                {
                    let (rv, t, r) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr);
                    let v = self.materialise(rv, t, r);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
                    self.terminate(Term::Goto(join));
                    continue;
                }
                let read = self.sum_get(&of, &m, o.clone());
                let held = self.into_temp(read, m.clone(), Repr::F64);
                let (rv, t, r) = self.index_on((held, m, Repr::F64), index, node, span)?;
                let (rv, t, r) = self.convert(rv, t, r, &ty, repr);
                let v = self.materialise(rv, t, r);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
                self.terminate(Term::Goto(join));
            }
            // Every tag in the cell was written by a widening into this sum.
            self.start(default);
            let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(invalid));
            self.terminate(Term::Unreachable);
            self.start(join);
            return Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr));
        }
        // A union whose members are all arrays, which the checker types as the
        // element they agree on. Which member the cell holds does not change
        // the read: an array and a `RegExpMatchArray` are the same `TsArray`,
        // `runtime/regex.c` putting one first, so the tag says nothing the
        // load has to know and the value is read out at a member's own type
        // and indexed there.
        if let Ty::Sum(u) = ot.inner() {
            let members = self.a.sums[*u as usize].members.clone();
            let all_arrays = !members.is_empty()
                && members.iter().all(|m| matches!(m, Ty::Array(_) | Ty::MatchResult | Ty::TemplateStrings));
            let member = members
                .iter()
                .find(|m| matches!(m, Ty::Array(_)))
                .or_else(|| members.first())
                .cloned();
            if let (true, Some(member)) = (all_arrays, member) {
                let (rv, t, r) =
                    self.convert(RValue::Use(o), ot.clone(), Repr::F64, &member, Repr::F64);
                let v = self.materialise(rv, t.clone(), r);
                return self.index_on((v, t, Repr::F64), index, node, span);
            }
        }
        // A union of records and layouts read at a key the program holds: a
        // switch on the tag, a record looked up and a layout's fields compared
        // with the key one by one, absent where none is it. The key is the
        // program's own at run time, so a layout is never read by the name a
        // cast said it would be.
        if self.a.keyed_unions.contains(&node)
            && let Ty::Sum(u) = ot.inner()
        {
            let of = ot.inner().clone();
            let members = self.a.sums[*u as usize].members.clone();
            let key = self.dict_key_of(index)?;
            let out = self.temp(ty.clone(), repr);
            let join = self.fresh();
            let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
            let mut arms: Vec<(Const, BlockId)> = Vec::new();
            let mut plan: Vec<(BlockId, Ty)> = Vec::new();
            for m in &members {
                let Some((_, t)) = self.a.slot_of(&of, m) else { continue };
                let b = self.fresh();
                arms.push((Const::Int(i64::from(t)), b));
                plan.push((b, m.clone()));
            }
            let default = self.fresh();
            self.terminate(Term::Switch { scrutinee: tag, arms, default });
            for (b, m) in plan {
                self.start(b);
                let read = self.sum_get(&of, &m, o.clone());
                let held = self.into_temp(read, m.clone(), Repr::F64);
                if let Ty::Dict(v) = &m {
                    let v = (**v).clone();
                    let want = v.clone().opt();
                    let got = self.dict_get_key(held, key.clone(), &v, want.clone(), Repr::F64, span)?;
                    let (rv, t, r) = self.convert(got, want, Repr::F64, &ty, repr);
                    let value = self.materialise(rv, t, r);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(value)));
                    self.terminate(Term::Goto(join));
                    continue;
                }
                if let Ty::Indexed { object, .. } = &m {
                    let inner = (**object).clone();
                    let (rv, _, _) = self.dispatch_dict_key(
                        key.clone(),
                        ty.clone(),
                        repr,
                        span,
                        |b, str_key| {
                            let rv = if let Ty::Iface(view) = inner.inner() {
                                b.view_index_get(held.clone(), *view, str_key)
                            } else {
                                let getter = b.property_getter(&m)?;
                                b.user_call(
                                    getter,
                                    vec![held.clone(), str_key, Operand::Const(Const::Int(1))],
                                    Ty::Unknown,
                                    Repr::F64,
                                )
                            };
                            Ok(b.convert(rv, Ty::Unknown, Repr::F64, &ty, repr))
                        },
                        |b, _| {
                            Ok(b.convert(
                                RValue::Use(Operand::Const(Const::Undef)),
                                Ty::Undef,
                                Repr::F64,
                                &ty,
                                repr,
                            ))
                        },
                    )?;
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                    continue;
                }
                let owner = match &m {
                    Ty::Class(c) => FieldOwner::Class(c.clone()),
                    Ty::Shape(i) | Ty::Iface(i) => FieldOwner::Shape(*i),
                    _ => return err(self.file, span, format!("indexing {m} by a key is not built")),
                };
                let names: Vec<String> = self.a.member_fields(&owner).iter().map(|f| f.name.clone()).collect();
                let (rv, _, _) = self.dispatch_dict_key(
                    key.clone(),
                    ty.clone(),
                    repr,
                    span,
                    |b, str_key| {
                        let arm_out = b.temp(ty.clone(), repr);
                        let arm_join = b.fresh();
                        for name in &names {
                            let literal = b.intern(name);
                            let test = b.rt_call(
                                "ts_str_eq",
                                vec![str_key.clone(), Operand::Const(Const::Str(literal))],
                                Ty::Bool,
                                Repr::Int,
                            );
                            let cond = b.into_temp(test, Ty::Bool, Repr::Int);
                            let found = b.fresh();
                            let next = b.fresh();
                            b.terminate(Term::If { cond, then: found, else_: next });
                            b.start(found);
                            let (rv, got, r) =
                                b.member_on((held.clone(), m.clone(), Repr::F64), name, node, span)?;
                            let (rv, t, r) = b.convert(rv, got, r, &ty, repr);
                            let value = b.materialise(rv, t, r);
                            b.emit(StmtKind::Assign(Place::Local(arm_out), RValue::Use(value)));
                            b.terminate(Term::Goto(arm_join));
                            b.start(next);
                        }
                        let (rv, t, r) = b.convert(
                            RValue::Use(Operand::Const(Const::Undef)),
                            Ty::Undef,
                            Repr::F64,
                            &ty,
                            repr,
                        );
                        let value = b.materialise(rv, t, r);
                        b.emit(StmtKind::Assign(Place::Local(arm_out), RValue::Use(value)));
                        b.terminate(Term::Goto(arm_join));
                        b.start(arm_join);
                        Ok((RValue::Use(Operand::Copy(Place::Local(arm_out))), ty.clone(), repr))
                    },
                    |b, _| Ok(b.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr)),
                )?;
                self.emit(StmtKind::Assign(Place::Local(out), rv));
                self.terminate(Term::Goto(join));
            }
            // Every tag in the cell was written by a widening into this sum.
            self.start(default);
            let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(invalid));
            self.terminate(Term::Unreachable);
            self.start(join);
            return Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr));
        }
        // A union whose members are all records. Each is a map at run time so
        // the lookup is the same call, and what the tag decides is only the
        // type the value comes back at: that is why this is a switch where the
        // array union above is an untag. The arms agree on the result, which
        // the checker made the union of what each member answers.
        if let Ty::Sum(u) = ot.inner() {
            let of = ot.inner().clone();
            let members = self.a.sums[*u as usize].members.clone();
            // The described box is not one of the records: what it holds
            // answers the name as that type would held alone.
            let records: Vec<&Ty> =
                members.iter().filter(|m| **m != Ty::Described).collect();
            let vals: Option<Vec<Ty>> = records
                .iter()
                .map(|m| match m {
                    Ty::Dict(v) => Some((**v).clone()),
                    _ => None,
                })
                .collect();
            if let Some(vals) = vals.filter(|v| !v.is_empty()) {
                let key = self.dict_key_of(index)?;
                let out = self.temp(ty.clone(), repr);
                let join = self.fresh();
                let tag = self.into_temp(RValue::SumTag(o.clone()), Ty::Num, Repr::Int);
                let mut arms: Vec<(Const, BlockId)> = Vec::new();
                let mut plan: Vec<(BlockId, Ty, Ty)> = Vec::new();
                for (m, v) in records.iter().zip(vals) {
                    let Some((_, t)) = self.a.slot_of(&of, m) else { continue };
                    let b = self.fresh();
                    arms.push((Const::Int(i64::from(t)), b));
                    plan.push((b, (*m).clone(), v));
                }
                let mut opaque = None;
                if let Some((_, t)) = self.a.slot_of(&of, &Ty::Described) {
                    let b = self.fresh();
                    arms.push((Const::Int(i64::from(t)), b));
                    opaque = Some(b);
                }
                let default = self.fresh();
                self.terminate(Term::Switch { scrutinee: tag, arms, default });
                if let Some(b) = opaque {
                    self.start(b);
                    let (rv, _, _) = self.dispatch_dict_key(
                        key.clone(),
                        ty.clone(),
                        repr,
                        span,
                        |b, str_key| {
                            let held = b.described_property_get(&o, &of, str_key)?;
                            Ok(b.convert(RValue::Use(held), Ty::Unknown, Repr::F64, &ty, repr))
                        },
                        |b, _| Ok(b.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr)),
                    )?;
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                }
                for (b, m, vty) in plan {
                    self.start(b);
                    let read = self.sum_get(&of, &m, o.clone());
                    let d = self.into_temp(read, m.clone(), Repr::F64);
                    let want = vty.clone().opt();
                    let got = self.dict_get_key(d, key.clone(), &vty, want.clone(), Repr::F64, span)?;
                    let (crv, ct, cr) =
                        self.convert(got, want, Repr::F64, &ty, repr);
                    let v = self.materialise(crv, ct, cr);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(v)));
                    self.terminate(Term::Goto(join));
                }
                // Every tag in the cell was written by a widening into this
                // sum, so nothing reaches here; it answers the absence rather
                // than trapping, an unreachable block still having to be well
                // formed.
                self.start(default);
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Undef)),
                ));
                self.terminate(Term::Goto(join));
                self.start(join);
                return Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr));
            }
        }
        // A record is keyed by strings and symbols (via its lazily allocated
        // symbol side-table), so the index dispatches through `dict_key_of`.
        if let Ty::Dict(v) = ot.inner() {
            let v = (**v).clone();
            let key = self.dict_key_of(index)?;
            let want = v.clone().opt();
            let got = self.dict_get_key(o, key, &v, want.clone(), Repr::F64, span)?;
            return Ok(self.dict_read_as(got, &v, want, &ty, repr));
        }
        // `o[k]` where the key is known: the same field access `o.k` lowers
        // to, with no lookup at run time. The key comes from the index's
        // *type* rather than its syntax, because the case this exists for is
        // `get<T, K extends keyof T>(o, k)`, where the index is a parameter
        // and the literal is what this instantiation settled `K` on.
        if matches!(ot.inner(), Ty::Shape(_) | Ty::Class(_) | Ty::Iface(_) | Ty::Fn(_) | Ty::Module(_)) {
            let plan = match self.a.index_plan(self.scope, index.node_id()) {
                Some(crate::infer::IndexKey::Set(names)) => Some((names.clone(), false)),
                Some(crate::infer::IndexKey::Fields(names)) => Some((names.clone(), true)),
                _ => None,
            };
            if let Some((names, open)) = plan {
                let (rv, kt, kr) = self.expr(index)?;
                let key = self.materialise(rv, kt.clone(), kr);
                let key = if kt.is_str() {
                    key
                } else {
                    self.to_string_op(key, &kt, kr, index.span())?
                };
                let output = self.temp(ty.clone(), repr);
                let join = self.fresh();
                for name in names {
                    let literal = self.intern(&name);
                    let test = self.rt_call("ts_str_eq", vec![key.clone(), Operand::Const(Const::Str(literal))], Ty::Bool, Repr::Int);
                    let cond = self.into_temp(test, Ty::Bool, Repr::Int);
                    let found = self.fresh();
                    let next = self.fresh();
                    self.terminate(Term::If { cond, then: found, else_: next });
                    self.start(found);
                    let (rv, got, r) = self.member_on((o.clone(), ot.clone(), _or), &name, node, span)?;
                    let (rv, _, _) = self.convert(rv, got, r, &ty, repr);
                    self.emit(StmtKind::Assign(Place::Local(output), rv));
                    self.terminate(Term::Goto(join));
                    self.start(next);
                }
                if open {
                    let absent = self.rt_call("ts_layout_key_absent", vec![key], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(absent));
                    let (rv, _, _) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr);
                    self.emit(StmtKind::Assign(Place::Local(output), rv));
                    self.terminate(Term::Goto(join));
                } else {
                    let invalid = self.rt_call("ts_unknown_cast", vec![], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(invalid));
                    self.terminate(Term::Unreachable);
                }
                self.start(join);
                return Ok((RValue::Use(Operand::Copy(Place::Local(output))), ty, repr));
            }
            if let Some(name) = self.evaluated_index_key(index)?
                && (*ot.inner() != Ty::Module(crate::loader::Dep::Builtin("globalThis"))
                    || crate::api::find("globalThis", &name).is_some()
                    || crate::api::nested_surface("globalThis", &name).is_some())
            {
                return self.member_on((o, ot, _or), &name, node, span);
            }
            if let Ty::Iface(view) = ot.inner()
                && self.a.cast_reads.contains(&node)
            {
                let (krv, kt, kr) = self.expr(index)?;
                let key = self.materialise(krv, kt.clone(), kr);
                if matches!(kt.inner(), Ty::Symbol | Ty::UniqueSym(_)) {
                    return Ok(self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr));
                }
                let key = if kt.is_str() && !kt.is_opt() {
                    key
                } else {
                    self.to_string_op(key, &kt, kr, index.span())?
                };
                let rv = self.view_index_get(o, *view, key);
                return Ok(self.convert(rv, Ty::Unknown, Repr::F64, &ty, repr));
            }
            if let Ty::Class(cname) = ot.inner()
                && self.a.classes.get(cname).is_some_and(|ci| ci.open)
            {
                let key = self.record_key(index)?;
                let (brv, bt, br) = self.convert(RValue::Use(o), ot, _or, &Ty::Unknown, Repr::F64);
                let boxed = self.materialise(brv, bt, br);
                let getter = self.property_getter(&Ty::Unknown)?;
                let rv = self.user_call(
                    getter,
                    vec![boxed, key, Operand::Const(Const::Int(1))],
                    Ty::Unknown,
                    Repr::F64,
                );
                return Ok(self.convert(rv, Ty::Unknown, Repr::F64, &ty, repr));
            }
            if *ot.inner() == Ty::Module(crate::loader::Dep::Builtin("globalThis")) {
                let rec = self.global_record(&Ty::Unknown)?;
                let key = self.dict_key_of(index)?;
                let rv = self.dict_get_key(rec, key, &Ty::Unknown, ty.clone(), repr, span)?;
                return Ok((rv, ty, repr));
            }
            return err(
                self.file,
                span,
                format!(
                    "indexing {} needs a key known here; `{}` is not one",
                    ot.inner(),
                    self.node_ty(index.node_id()).inner()
                ),
            );
        }
        if matches!(ot.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
            // Not the runtime helper: the module's own form of it, so the
            // fast path inlines into the caller and a scan pays no call per
            // character. An index already held as an integer goes to the form
            // that takes one, because turning it into a double to turn it back
            // cost more than the load it guards.
            let (irv, it, ir) = self.expr(index)?;
            self.str_index_used = true;
            let (i, which) = if ir == Repr::Int && it.is_num() {
                (self.materialise(irv, it, ir), "ts.str.index.i")
            } else {
                let (rv, t, r) = self.convert(irv, it, ir, &Ty::Num, Repr::F64);
                (self.materialise(rv, t, r), "ts.str.index")
            };
            let rv =
                RValue::Call { func: Callee::Static(which.to_string()), args: vec![o, i] };
            return Ok((rv, ty, repr));
        }
        if matches!(ot.inner(), Ty::Union(_) | Ty::Sum(_))
            && !self.a.described_reads.contains(&node)
            && let Some(name) = self.evaluated_index_key(index)?
        {
            return self.member_on((o, ot, _or), &name, node, span);
        }
        if matches!(ot.inner(), Ty::Sum(_))
            && (self.a.described_reads.contains(&node)
                || self.a.tagged_members(ot.inner()).is_some())
        {
            let (krv, kt, kr) = self.expr(index)?;
            let key = self.materialise(krv, kt.clone(), kr);
            let (brv, bt, br) = self.convert(RValue::Use(o), ot, _or, &Ty::Unknown, Repr::F64);
            let boxed = self.materialise(brv, bt, br);
            let dk = self.dict_key_from_val(key, kt, kr, index.span())?;
            return self.dispatch_dict_key(
                dk,
                ty.clone(),
                repr,
                span,
                |b, str_key| {
                    let getter = b.property_getter(&Ty::Unknown)?;
                    let rv = b.user_call(
                        getter,
                        vec![boxed.clone(), str_key, Operand::Const(Const::Int(1))],
                        Ty::Unknown,
                        Repr::F64,
                    );
                    Ok(b.convert(rv, Ty::Unknown, Repr::F64, &ty, repr))
                },
                |b, sym| {
                    let absent = b.into_temp(
                        RValue::Binary(BinOp::Eq, boxed.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (bad, ok) = (b.fresh(), b.fresh());
                    b.terminate(Term::If { cond: absent, then: bad, else_: ok });
                    b.start(bad);
                    let sym_name = b.intern("Symbol");
                    let throws = b.rt_call(
                        "ts_null_read",
                        vec![Operand::Const(Const::Int(0)), Operand::Const(Const::Str(sym_name))],
                        Ty::Void,
                        Repr::Int,
                    );
                    b.emit(StmtKind::Eval(throws));
                    b.terminate(Term::Unreachable);
                    b.start(ok);
                    let rv = b.unknown_get_sym(boxed.clone(), sym, ty.clone(), repr);
                    Ok((rv, ty.clone(), repr))
                },
            );
        }
        if *ot.inner() == Ty::Unknown {
            let (krv, kt, kr) = self.expr(index)?;
            let key = self.materialise(krv, kt.clone(), kr);
            let dk = self.dict_key_from_val(key, kt, kr, index.span())?;
            return self.dispatch_dict_key(
                dk,
                ty.clone(),
                repr,
                span,
                |b, str_key| {
                    let absent = b.into_temp(
                        RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (bad, ok) = (b.fresh(), b.fresh());
                    b.terminate(Term::If { cond: absent, then: bad, else_: ok });
                    b.start(bad);
                    let throws = b.rt_call(
                        "ts_null_read",
                        vec![Operand::Const(Const::Int(0)), str_key.clone()],
                        Ty::Void,
                        Repr::Int,
                    );
                    b.emit(StmtKind::Eval(throws));
                    b.terminate(Term::Unreachable);
                    b.start(ok);
                    let getter = b.property_getter(&Ty::Unknown)?;
                    let rv = b.user_call(
                        getter,
                        vec![o.clone(), str_key, Operand::Const(Const::Int(1))],
                        Ty::Unknown,
                        Repr::F64,
                    );
                    Ok(b.convert(rv, Ty::Unknown, Repr::F64, &ty, repr))
                },
                |b, sym| {
                    let absent = b.into_temp(
                        RValue::Binary(BinOp::Eq, o.clone(), Operand::Const(Const::Undef)),
                        Ty::Bool,
                        Repr::Int,
                    );
                    let (bad, ok) = (b.fresh(), b.fresh());
                    b.terminate(Term::If { cond: absent, then: bad, else_: ok });
                    b.start(bad);
                    let sym_name = b.intern("Symbol");
                    let throws = b.rt_call(
                        "ts_null_read",
                        vec![Operand::Const(Const::Int(0)), Operand::Const(Const::Str(sym_name))],
                        Ty::Void,
                        Repr::Int,
                    );
                    b.emit(StmtKind::Eval(throws));
                    b.terminate(Term::Unreachable);
                    b.start(ok);
                    let rv = b.unknown_get_sym(o.clone(), sym, ty.clone(), repr);
                    Ok((rv, ty.clone(), repr))
                },
            );
        }
        let (irv, it, ir) = self.expr(index)?;
        let num = it.is_num();
        let idx = self.materialise(irv, it.clone(), ir);
        // A key held as `any` is a property key: the element its canonical
        // index names, and none where it names no element, which is -1 and
        // out of range for the read below.
        let (idx, ir, num) = if matches!(it.inner(), Ty::Any | Ty::Unknown | Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) && matches!(ot.inner(), Ty::Array(_)) {
            let at = self.temp(Ty::Num, Repr::Int);
            let (keyed, done) = (self.fresh(), self.fresh());
            // A number names the element its digits would, so it is read
            // without making them: Hono's route parameters are numbers held
            // as `any`, each printed and parsed back to index the match.
            let of = it.inner().clone();
            match if matches!(of, Ty::Any | Ty::Unknown) { self.a.slot_of(&of, &Ty::Num) } else { None } {
                Some((_, tag)) => {
                    let absent = self.into_temp(RValue::Binary(BinOp::Eq, idx.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
                    let (tagged, numeric) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: absent, then: keyed, else_: tagged });
                    self.start(tagged);
                    let held = self.into_temp(RValue::SumTag(idx.clone()), Ty::Num, Repr::Int);
                    let is_num = self.into_temp(RValue::Binary(BinOp::Eq, held, Operand::Const(Const::Int(i64::from(tag)))), Ty::Bool, Repr::Int);
                    self.terminate(Term::If { cond: is_num, then: numeric, else_: keyed });
                    self.start(numeric);
                    let value = self.sum_get(&of, &Ty::Num, idx.clone());
                    let value = self.into_temp(value, Ty::Num, Repr::F64);
                    let element = self.rt_call("ts_array_num_index", vec![value], Ty::Num, Repr::Int);
                    self.emit(StmtKind::Assign(Place::Local(at), element));
                    self.terminate(Term::Goto(done));
                }
                None => self.terminate(Term::Goto(keyed)),
            }
            self.start(keyed);
            let key = self.to_string_op(idx, &it, ir, index.span())?;
            let found = self.rt_call("ts_array_key_index", vec![key.clone()], Ty::Num, Repr::Int);
            let found = self.into_temp(found, Ty::Num, Repr::Int);
            let names = self.into_temp(
                RValue::Binary(BinOp::Eq, found.clone(), Operand::Const(Const::Int(-2))),
                Ty::Bool,
                Repr::Int,
            );
            let property = self.fresh();
            let element = self.fresh();
            self.terminate(Term::If { cond: names, then: property, else_: element });
            self.start(property);
            let trap = self.rt_call("ts_array_key_property", vec![key], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(trap));
            self.terminate(Term::Unreachable);
            self.start(element);
            self.emit(StmtKind::Assign(Place::Local(at), RValue::Use(found)));
            self.terminate(Term::Goto(done));
            self.start(done);
            (Operand::Copy(Place::Local(at)), Repr::Int, true)
        } else {
            (idx, ir, num)
        };
        let Some(l) = o.local() else {
            return err(self.file, span, "this index expression is not supported yet in the MIR builder");
        };
        let m_span = span;
        match ot.inner() {
            Ty::Array(_) | Ty::TypedArray(_) | Ty::MatchResult | Ty::TemplateStrings | Ty::Arguments => {
                let (elem_ty, er) = match ot.inner() {
                    // A match result is an array of the groups: the `TsArray`
                    // is its first field, so the load is an array's own. A
                    // group that did not take part is a null in the payload,
                    // which is what `undefined` already is for an optional
                    // string, so the element type carries that rather than
                    // reading the null back as an empty string.
                    Ty::MatchResult => (Ty::Str.opt(), Repr::F64),
                    Ty::TemplateStrings => (Ty::Str, Repr::F64),
                    // The `TsArray` behind `arguments`, whose elements are
                    // the tagged words the call passed.
                    Ty::Arguments => (Ty::Unknown, Repr::F64),
                    Ty::Array(elem) => {
                        let e = (**elem).clone();
                        let e = if e.is_num() { Ty::Num } else { e };
                        let r = self.elem_r(&e);
                        (e, r)
                    }
                    // A typed array's element is a `number` whatever its
                    // width, and the load is what widens the payload into
                    // one. Which `number` is the width's to say: an integer
                    // for every integer width, and a double for the two float
                    // ones, there being no `i64` holding 3.7.
                    Ty::TypedArray(p) => (p.elem_ty(), p.repr()),
                    _ => (Ty::Num, Repr::Int),
                };
                // Kept before the truncation, because a fractional index is
                // not an element and `to_int` is what would silently make it
                // one. Only a `Repr::F64` index can be fractional, so a loop
                // counter costs nothing here.
                let whole = (ir == Repr::F64 && num).then(|| idx.clone());
                let idx = self.to_int(idx);

                // Two different readings of the same syntax. Where the index
                // was proved in range, or where the program asked for
                // TypeScript's default typing, the read is a plain element and
                // going outside traps. Under noUncheckedIndexedAccess it is
                // `T | undefined` and going outside yields undefined, which
                // means the read itself is a branch.
                if (!ty.is_opt() && !matches!(ty, Ty::Unknown | Ty::Any)) || self.proved_in_range(node) {
                    self.bounds_check(o, idx.clone(), node, whole);
                    let load = RValue::Load(Place::Index { base: l, index: Box::new(idx) });
                    let (load, elem_ty, er) = match ot.inner() {
                        Ty::TypedArray(p) => self.elem_after_load(*p, load),
                        _ => (load, elem_ty, er),
                    };
                    return Ok(self.convert(load, elem_ty, er, &ty, repr));
                }

                let out = self.temp(ty.clone(), repr);
                let len = self.into_temp(RValue::Len(o), Ty::Num, Repr::Int);
                let below = self.into_temp(
                    RValue::Binary(BinOp::Ge, idx.clone(), Operand::Const(Const::Int(0))),
                    Ty::Bool,
                    Repr::Int,
                );
                let above = self.into_temp(
                    RValue::Binary(BinOp::Lt, idx.clone(), len),
                    Ty::Bool,
                    Repr::Int,
                );
                let mut in_range =
                    self.into_temp(RValue::Binary(BinOp::BitAnd, below, above), Ty::Bool, Repr::Int);
                // `a[1.5]` is `undefined` under this typing, which is node's
                // answer: the index names no element, exactly as `a[10]` names
                // none.
                if let Some(w) = whole {
                    let ok = self.integral(w, Repr::F64);
                    in_range = self.into_temp(
                        RValue::Binary(BinOp::BitAnd, in_range, ok),
                        Ty::Bool,
                        Repr::Int,
                    );
                }
                let have = self.fresh();
                let missing = self.fresh();
                let join = self.fresh();
                self.terminate(Term::If { cond: in_range, then: have, else_: missing });

                self.start(have);
                let load = RValue::Load(Place::Index { base: l, index: Box::new(idx) });
                let (load, elem_ty, er) = match ot.inner() {
                    Ty::TypedArray(p) => self.elem_after_load(*p, load),
                    _ => (load, elem_ty, er),
                };
                let (widened, _, _) = self.convert(load, elem_ty, er, &ty, repr);
                self.emit(StmtKind::Assign(Place::Local(out), widened));
                self.terminate(Term::Goto(join));

                self.start(missing);
                self.emit(StmtKind::Assign(
                    Place::Local(out),
                    RValue::Use(Operand::Const(Const::Undef)),
                ));
                self.terminate(Term::Goto(join));

                self.start(join);
                Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
            }
            // A tuple's positions may differ in type, so a literal index is
            // one field read; an index the source computes is a test against
            // each position in turn, the one that matches converted to the
            // type the checker joined them to, and past the end the absence
            // a checked read admits or the trap an unchecked one is.
            Ty::Tuple(items) => {
                let Expression::NumericLiteral(n) = index else {
                    let Some(l) = o.local() else {
                        return err(self.file, m_span, "this tuple is not supported yet in the MIR builder");
                    };
                    let (irv, it, ir) = self.expr(index)?;
                    let (irv, _, _) = self.convert(irv, it, ir, &Ty::Num, Repr::Int);
                    let at = self.into_temp(irv, Ty::Num, Repr::Int);
                    return self.tuple_at(l, items, at, ty, repr);
                };
                let at = n.value as usize;
                let Some(ety) = items.get(at).cloned() else {
                    return err(self.file, m_span, format!("this tuple has no element {at}"));
                };
                let Some(&shape) = self.a.tuple_shape.get(items.as_slice()) else {
                    return err(self.file, m_span, "this tuple type has no layout");
                };
                let Some(l) = o.local() else {
                    return err(self.file, m_span, "this tuple is not supported yet in the MIR builder");
                };
                let load = RValue::Load(Place::Field {
                    base: l,
                    index: at as u32,
                    owner: FieldOwner::Tuple(shape),
                });
                Ok(self.convert(load, ety, Repr::F64, &ty, repr))
            }
            other => err(self.file, m_span, format!("indexing {other} is not supported yet in the MIR builder")),
        }
    }

    /// `t[i]` for an `i` the source computed: each position tested in turn,
    /// the one that matches read and converted to what the read answers.
    /// Past the tuple's own length, which an optional trailing position may
    /// fall outside of, the read is absent where its type admits that and a
    /// trap where an unchecked read said it cannot be.
    fn tuple_at(
        &mut self, base: LocalId, items: &crate::ty::TupleTy, at: Operand, ty: Ty, repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let Some(&shape) = self.a.tuple_shape.get(items.as_slice()) else {
            return err(self.file, self.span, "this tuple type has no layout");
        };
        let value = Operand::Copy(Place::Local(base));
        let length = self.tuple_length(&value, items);
        let out = self.temp(ty.clone(), repr);
        let join = self.fresh();
        for (index, ety) in items.iter().enumerate() {
            let here = self.into_temp(
                RValue::Binary(BinOp::Eq, at.clone(), Operand::Const(Const::Int(index as i64))),
                Ty::Bool,
                Repr::Int,
            );
            let present = self.into_temp(
                RValue::Binary(BinOp::Gt, length.clone(), Operand::Const(Const::Int(index as i64))),
                Ty::Bool,
                Repr::Int,
            );
            let hit = self.into_temp(RValue::Binary(BinOp::BitAnd, here, present), Ty::Bool, Repr::Int);
            let read = self.fresh();
            let next = self.fresh();
            self.terminate(Term::If { cond: hit, then: read, else_: next });
            self.start(read);
            let load = RValue::Load(Place::Field { base, index: index as u32, owner: FieldOwner::Tuple(shape) });
            let (rv, _, _) = self.convert(load, ety.clone(), Repr::F64, &ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(next);
        }
        if ty.is_opt() {
            let (rv, _, _) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, &ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
        } else {
            let trap = self.rt_call("ts_oob", vec![at, length], Ty::Void, Repr::Int);
            self.emit(StmtKind::Eval(trap));
            self.terminate(Term::Unreachable);
        }
        self.start(join);
        Ok((RValue::Use(Operand::Copy(Place::Local(out))), ty, repr))
    }

    /// Convert a `dict_get` / `dict_get_key` result (`v.opt()`) to the target
    /// read type `(ty, repr)`, safely handling non-optional `unchecked_index`
    /// reads (including boxed-optional value types like `boolean`).
    fn dict_read_as(
        &mut self,
        got: RValue,
        v: &Ty,
        want: Ty,
        ty: &Ty,
        repr: Repr,
    ) -> (RValue, Ty, Repr) {
        if !ty.is_opt() && want.is_opt() && crate::ty::opt_boxed(v) {
            let val = self.materialise(got, want.clone(), Repr::F64);
            let out = self.temp(ty.clone(), repr);
            let absent = self.is_nullish(val.clone(), &want);
            let (miss_bb, hit_bb, join_bb) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: absent, then: miss_bb, else_: hit_bb });
            self.start(miss_bb);
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(zero_of(ty, repr))));
            self.terminate(Term::Goto(join_bb));
            self.start(hit_bb);
            let (rv, _, _) = self.convert(RValue::Use(val), want, Repr::F64, ty, repr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join_bb));
            self.start(join_bb);
            return (RValue::Use(Operand::Copy(Place::Local(out))), ty.clone(), repr);
        }
        self.convert(got, want, Repr::F64, ty, repr)
    }

    /// Assigning at or past the end of an array extends it, so the payload has
    /// to be grown before the store. The branch is built here rather than in
    /// the emitter because it is control flow, and control flow belongs in the
    /// graph: it is what lets a later pass remove the check when the index is
    /// provably in range.
    pub(in crate::build) fn ensure_capacity(&mut self, arr: Operand, index: Operand) {
        let len = self.into_temp(RValue::Len(arr.clone()), Ty::Num, Repr::Int);
        let in_range =
            self.into_temp(RValue::Binary(BinOp::Lt, index.clone(), len), Ty::Bool, Repr::Int);
        let grow = self.fresh();
        let join = self.fresh();
        self.terminate(Term::If { cond: in_range, then: join, else_: grow });
        self.start(grow);
        let rv = self.rt_call("ts_array_ensure", vec![arr, index], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.terminate(Term::Goto(join));
        self.start(join);
    }

    /// A read outside the array traps. `infer.rs` marks the accesses it proved
    /// in range, and those skip the check entirely.
    ///
    /// `whole` is the index before it was truncated, where it was written as a
    /// double: `a[1.5]` is not an element, and this compiler answers a read
    /// that is not one by trapping rather than by inventing a value, which is
    /// the position `README.md` already records for `a[10]`.
    fn bounds_check(
        &mut self,
        arr: Operand,
        index: Operand,
        node: NodeId,
        whole: Option<Operand>,
    ) {
        if self.proved_in_range(node) {
            return;
        }
        let len = self.into_temp(RValue::Len(arr), Ty::Num, Repr::Int);
        let mut in_range = self.into_temp(
            RValue::Binary(BinOp::Lt, index.clone(), len.clone()),
            Ty::Bool,
            Repr::Int,
        );
        if let Some(w) = whole {
            let whole = self.integral(w, Repr::F64);
            in_range =
                self.into_temp(RValue::Binary(BinOp::BitAnd, in_range, whole), Ty::Bool, Repr::Int);
        }
        let nonneg = self.into_temp(
            RValue::Binary(BinOp::Ge, index.clone(), Operand::Const(Const::Int(0))),
            Ty::Bool,
            Repr::Int,
        );
        let ok = self.fresh();
        let oob = self.fresh();
        let lower_ok = self.fresh();
        self.terminate(Term::If { cond: nonneg, then: lower_ok, else_: oob });
        self.start(lower_ok);
        self.terminate(Term::If { cond: in_range, then: ok, else_: oob });
        self.start(oob);
        let rv = self.rt_call("ts_oob", vec![index, len], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(rv));
        self.terminate(Term::Unreachable);
        self.start(ok);
    }

    /// Whether a number is a whole one, as `trunc(x) == x`.
    ///
    /// Only a `Repr::F64` value can fail it, so nothing is emitted for an
    /// integer and the caller is what decides. A `NaN` answers false, which is
    /// the answer that makes `a[NaN]` out of range rather than element zero.
    pub(in crate::build) fn integral(&mut self, v: Operand, r: Repr) -> Operand {
        if r == Repr::Int {
            return Operand::Const(Const::Bool(true));
        }
        // The cast outright rather than through `to_int`, which asks the local
        // what representation it is in. A `number | undefined` narrowed to a
        // number is held as a double and its local says `Repr::Int`, so that
        // question has an answer the storage disagrees with;
        // `tests/conformance/optional_index.ts` is the shape, and the round
        // trip it produced was `sitofp i64` over a `double`.
        let back = self.into_temp(
            RValue::Cast { op: CastOp::F64ToInt, val: v.clone() },
            Ty::Num,
            Repr::Int,
        );
        let back = self.coerce(back, Ty::Num, Repr::Int, Repr::F64);
        self.into_temp(RValue::Binary(BinOp::Eq, back, v), Ty::Bool, Repr::Int)
    }

    fn builtin_symbol_member(
        &mut self,
        recv: (Operand, Ty, Repr),
        sym: &str,
        want: &Ty,
        want_repr: Repr,
        span: Span,
    ) -> R<Option<(RValue, Ty, Repr)>> {
        let (o, ot, or_) = recv;
        if sym == "toStringTag" {
            let Some(tag) = crate::ty::builtin_to_string_tag(ot.inner()) else {
                return Ok(None);
            };
            let s = self.intern(tag);
            return Ok(Some(self.convert(
                RValue::Use(Operand::Const(Const::Str(s))),
                Ty::Str,
                Repr::F64,
                want,
                want_repr,
            )));
        }
        if matches!(sym, "dispose" | "asyncDispose") {
            let is_async = sym == "asyncDispose";
            let Some((helper, ret_ty)) = crate::ty::builtin_dispose_helper(ot.inner(), is_async) else {
                return Ok(None);
            };
            let recv_ty = ot.inner().clone();
            let (recv_rv, _, _) = self.convert(RValue::Use(o), ot, or_, &recv_ty, Repr::F64);
            let captured = self.materialise(recv_rv, recv_ty.clone(), Repr::F64);
            let env_shape = self.envs.len() as u32;
            self.envs.push(vec![crate::mir::EnvSlot {
                ll: "ptr",
                ty: recv_ty.clone(),
                cell: false,
            }]);
            let fn_ty = crate::ty::FnTy::new(Vec::new(), ret_ty.clone());
            let func = format!("ts.builtin.{sym}.{env_shape}");
            let meta_name = if is_async { "[Symbol.asyncDispose]" } else { "[Symbol.dispose]" };
            self.record_fn_meta(&func, meta_name, 0, crate::build::FnKind::Plain, None);
            let saved = self.swap_out();
            let (env, _, _) = self.start_adapter_body(&func, &fn_ty, Ty::Undef, Some(env_shape));
            let val = self.into_temp(
                RValue::Load(Place::Field {
                    base: env,
                    index: 0,
                    owner: FieldOwner::Env(env_shape),
                }),
                recv_ty,
                Repr::F64,
            );
            let call_repr = if ret_ty == Ty::Void { Repr::Int } else { Repr::F64 };
            let call = self.rt_call(helper, vec![val], ret_ty.clone(), call_repr);
            let body = self.finish_adapter_body(call, ret_ty, call_repr, &fn_ty.ret);
            self.swap_in(saved);
            self.extra.push(body);
            let closure = RValue::Closure {
                func,
                env: vec![captured],
                env_shape,
                kind: ClosureKind::Fresh,
                function_kind: crate::ty::FunctionKind::NonConstructor,
            };
            let made_ty = Ty::Fn(Arc::new(fn_ty));
            return Ok(Some(self.convert(closure, made_ty, Repr::F64, want, want_repr)));
        }
        if sym == "toPrimitive" {
            match ot.inner() {
                Ty::Symbol | Ty::UniqueSym(_) => {
                    let (recv_rv, _, _) = self.convert(RValue::Use(o), ot, or_, &Ty::Symbol, Repr::F64);
                    let captured = self.materialise(recv_rv, Ty::Symbol, Repr::F64);
                    let env_shape = self.envs.len() as u32;
                    self.envs.push(vec![crate::mir::EnvSlot {
                        ll: "ptr",
                        ty: Ty::Symbol,
                        cell: false,
                    }]);
                    let fn_ty = crate::ty::FnTy::with_rest(vec![Ty::Str.opt()], Ty::Symbol, 0, false);
                    let func = format!("ts.symbol.to_primitive.{env_shape}");
                    self.record_fn_meta(&func, "[Symbol.toPrimitive]", 1, crate::build::FnKind::Plain, None);
                    let saved = self.swap_out();
                    let (env, _, _) = self.start_adapter_body(&func, &fn_ty, Ty::Undef, Some(env_shape));
                    let load = RValue::Load(Place::Field {
                        base: env,
                        index: 0,
                        owner: FieldOwner::Env(env_shape),
                    });
                    let body = self.finish_adapter_body(load, Ty::Symbol, Repr::F64, &fn_ty.ret);
                    self.swap_in(saved);
                    self.extra.push(body);
                    let closure = RValue::Closure {
                        func,
                        env: vec![captured],
                        env_shape,
                        kind: ClosureKind::Fresh,
                        function_kind: crate::ty::FunctionKind::NonConstructor,
                    };
                    let made_ty = Ty::Fn(Arc::new(fn_ty));
                    return Ok(Some(self.convert(closure, made_ty, Repr::F64, want, want_repr)));
                }
                Ty::Date => {
                    let ret_ty = match want.inner() {
                        Ty::Fn(f) => f.ret.clone(),
                        _ => Ty::Unknown,
                    };
                    let (recv_rv, _, _) = self.convert(RValue::Use(o), ot, or_, &Ty::Date, Repr::F64);
                    let captured = self.materialise(recv_rv, Ty::Date, Repr::F64);
                    let env_shape = self.envs.len() as u32;
                    self.envs.push(vec![crate::mir::EnvSlot {
                        ll: "ptr",
                        ty: Ty::Date,
                        cell: false,
                    }]);
                    let fn_ty = crate::ty::FnTy::new(vec![Ty::Str], ret_ty.clone());
                    let func = format!("ts.date.to_primitive.{env_shape}");
                    self.record_fn_meta(&func, "[Symbol.toPrimitive]", 1, crate::build::FnKind::Plain, None);
                    let saved = self.swap_out();
                    let (env, params, _) = self.start_adapter_body(&func, &fn_ty, Ty::Undef, Some(env_shape));
                    let hint = Operand::Copy(Place::Local(params[0]));
                    let date = self.into_temp(
                        RValue::Load(Place::Field {
                            base: env,
                            index: 0,
                            owner: FieldOwner::Env(env_shape),
                        }),
                        Ty::Date,
                        Repr::F64,
                    );
                    let out = self.temp(ret_ty.clone(), Repr::F64);
                    let s_number = self.intern("number");
                    let s_string = self.intern("string");
                    let s_default = self.intern("default");
                    let is_num_rv = self.rt_call(
                        "ts_str_eq",
                        vec![hint.clone(), Operand::Const(Const::Str(s_number))],
                        Ty::Bool,
                        Repr::Int,
                    );
                    let is_num = self.into_temp(is_num_rv, Ty::Bool, Repr::Int);
                    let (num_bb, check_str_bb, check_def_bb, str_bb, bad_bb, join_bb) = (
                        self.fresh(),
                        self.fresh(),
                        self.fresh(),
                        self.fresh(),
                        self.fresh(),
                        self.fresh(),
                    );
                    self.terminate(Term::If { cond: is_num, then: num_bb, else_: check_str_bb });

                    self.start(num_bb);
                    let ms = self.rt_call("ts_date_time", vec![date.clone()], Ty::Num, Repr::F64);
                    let (ms_box, _, _) = self.convert(ms, Ty::Num, Repr::F64, &ret_ty, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), ms_box));
                    self.terminate(Term::Goto(join_bb));

                    self.start(check_str_bb);
                    let is_str_rv = self.rt_call(
                        "ts_str_eq",
                        vec![hint.clone(), Operand::Const(Const::Str(s_string))],
                        Ty::Bool,
                        Repr::Int,
                    );
                    let is_str = self.into_temp(is_str_rv, Ty::Bool, Repr::Int);
                    self.terminate(Term::If { cond: is_str, then: str_bb, else_: check_def_bb });

                    self.start(check_def_bb);
                    let is_def_rv = self.rt_call(
                        "ts_str_eq",
                        vec![hint.clone(), Operand::Const(Const::Str(s_default))],
                        Ty::Bool,
                        Repr::Int,
                    );
                    let is_def = self.into_temp(is_def_rv, Ty::Bool, Repr::Int);
                    self.terminate(Term::If { cond: is_def, then: str_bb, else_: bad_bb });

                    self.start(str_bb);
                    let text = self.date_zone_string(date, "ts_intl_zone_date_string");
                    let (text_box, _, _) = self.convert(text, Ty::Str, Repr::F64, &ret_ty, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), text_box));
                    self.terminate(Term::Goto(join_bb));

                    self.start(bad_bb);
                    let prefix = self.intern("Invalid hint: ");
                    let msg_rv = self.rt_call(
                        "ts_str_concat",
                        vec![Operand::Const(Const::Str(prefix)), hint],
                        Ty::Str,
                        Repr::F64,
                    );
                    let msg = self.into_temp(msg_rv, Ty::Str, Repr::F64);
                    let throws = self.rt_call("ts_type_error", vec![msg], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(throws));
                    self.terminate(Term::Unreachable);

                    self.start(join_bb);
                    let body = self.finish_adapter_body(
                        RValue::Use(Operand::Copy(Place::Local(out))),
                        ret_ty,
                        Repr::F64,
                        &fn_ty.ret,
                    );
                    self.swap_in(saved);
                    self.extra.push(body);
                    let closure = RValue::Closure {
                        func,
                        env: vec![captured],
                        env_shape,
                        kind: ClosureKind::Fresh,
                        function_kind: crate::ty::FunctionKind::NonConstructor,
                    };
                    let made_ty = Ty::Fn(Arc::new(fn_ty));
                    return Ok(Some(self.convert(closure, made_ty, Repr::F64, want, want_repr)));
                }
                _ => return Ok(None),
            }
        }
        if matches!(ot.inner(), Ty::RegExp | Ty::Regex)
            && matches!(sym, "match" | "matchAll" | "replace" | "search" | "split")
        {
            match sym {
                "match" => self.runtime_array(&Ty::Str, "match", span)?,
                "matchAll" => self.runtime_array(&Ty::MatchResult, "matchAll", span)?,
                "split" => self.runtime_array(&Ty::Str, "split", span)?,
                _ => {}
            }
            let (rx_rv, _, _) = self.convert(RValue::Use(o), ot, or_, &Ty::RegExp, Repr::F64);
            let captured = self.materialise(rx_rv, Ty::RegExp, Repr::F64);
            let env_shape = self.envs.len() as u32;
            self.envs.push(vec![crate::mir::EnvSlot {
                ll: "ptr",
                ty: Ty::RegExp,
                cell: false,
            }]);
            let (fn_ty, meta_name, meta_len) = match sym {
                "match" => (
                    crate::ty::FnTy::new(vec![Ty::Str], Ty::MatchResult.opt_with(crate::ty::Nullish::NULL)),
                    "[Symbol.match]",
                    1,
                ),
                "matchAll" => (
                    crate::ty::FnTy::new(vec![Ty::Str], Ty::Iter(Arc::new(Ty::MatchResult))),
                    "[Symbol.matchAll]",
                    1,
                ),
                "replace" => (
                    crate::ty::FnTy::new(vec![Ty::Str, Ty::Str], Ty::Str),
                    "[Symbol.replace]",
                    2,
                ),
                "search" => (
                    crate::ty::FnTy::new(vec![Ty::Str], Ty::Num),
                    "[Symbol.search]",
                    1,
                ),
                "split" => (
                    crate::ty::FnTy::with_rest(
                        vec![Ty::Str, Ty::Num.opt()],
                        Ty::Array(Arc::new(Ty::Str)),
                        1,
                        false,
                    ),
                    "[Symbol.split]",
                    2,
                ),
                _ => unreachable!(),
            };
            let func = format!("ts.regexp.{sym}.{env_shape}");
            self.record_fn_meta(&func, meta_name, meta_len, crate::build::FnKind::Plain, None);
            let saved = self.swap_out();
            let (env, params, _) = self.start_adapter_body(&func, &fn_ty, Ty::Undef, Some(env_shape));
            let rx = self.into_temp(
                RValue::Load(Place::Field {
                    base: env,
                    index: 0,
                    owner: FieldOwner::Env(env_shape),
                }),
                Ty::RegExp,
                Repr::F64,
            );
            let subject = Operand::Copy(Place::Local(params[0]));
            let fnref = Operand::Const(Const::Undef);
            let result = match sym {
                "match" => self.rt_call("ts_re_match_dyn", vec![subject, rx], fn_ty.ret.clone(), Repr::F64),
                "matchAll" => self.rt_call(
                    "ts_re_match_iter",
                    vec![subject, fnref, rx, Operand::Const(Const::Int(0)), Operand::Const(Const::Undef)],
                    fn_ty.ret.clone(),
                    Repr::F64,
                ),
                "search" => self.rt_call("ts_re_search", vec![subject, fnref, rx], Ty::Num, Repr::F64),
                "replace" => {
                    let with = Operand::Copy(Place::Local(params[1]));
                    let g = self.rt_call("ts_regexp_global", vec![rx.clone()], Ty::Bool, Repr::Int);
                    let global = self.into_temp(g, Ty::Bool, Repr::Int);
                    self.rt_call(
                        "ts_re_replace",
                        vec![subject, fnref, rx, Operand::Const(Const::Int(0)), with, global, Operand::Const(Const::Undef)],
                        Ty::Str,
                        Repr::F64,
                    )
                }
                "split" => {
                    let arr_ty = Ty::Array(Arc::new(Ty::Str));
                    let limit = Operand::Copy(Place::Local(params[1]));
                    let split_rv = self.rt_call("ts_re_split", vec![subject, fnref, rx], arr_ty.clone(), Repr::F64);
                    let res = self.materialise(split_rv, arr_ty.clone(), Repr::F64);
                    let out = self.temp(arr_ty.clone(), Repr::F64);
                    let absent = self.is_nullish(limit.clone(), &Ty::Num.opt());
                    let (keep_bb, check_bb, cut_bb, join_bb) =
                        (self.fresh(), self.fresh(), self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: absent, then: keep_bb, else_: check_bb });
                    self.start(check_bb);
                    let (lrv, _, _) = self.convert(RValue::Use(limit), Ty::Num.opt(), Repr::F64, &Ty::Num, Repr::F64);
                    let lim = self.materialise(lrv, Ty::Num, Repr::F64);
                    let apply = self.into_temp(
                        RValue::Binary(BinOp::Ge, lim.clone(), Operand::Const(Const::F64(0.0f64.to_bits()))),
                        Ty::Bool,
                        Repr::Int,
                    );
                    self.terminate(Term::If { cond: apply, then: cut_bb, else_: keep_bb });
                    self.start(cut_bb);
                    let sliced = self.rt_call(
                        "ts_array_slice",
                        vec![
                            res.clone(),
                            Operand::Const(Const::F64(0.0f64.to_bits())),
                            lim,
                            Operand::Const(Const::Bool(true)),
                        ],
                        arr_ty,
                        Repr::F64,
                    );
                    self.emit(StmtKind::Assign(Place::Local(out), sliced));
                    self.terminate(Term::Goto(join_bb));
                    self.start(keep_bb);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(res)));
                    self.terminate(Term::Goto(join_bb));
                    self.start(join_bb);
                    RValue::Use(Operand::Copy(Place::Local(out)))
                }
                _ => unreachable!(),
            };
            let body = self.finish_adapter_body(result, fn_ty.ret.clone(), Repr::F64, &fn_ty.ret);
            self.swap_in(saved);
            self.extra.push(body);
            let closure = RValue::Closure {
                func,
                env: vec![captured],
                env_shape,
                kind: ClosureKind::Fresh,
                function_kind: crate::ty::FunctionKind::NonConstructor,
            };
            let made_ty = Ty::Fn(Arc::new(fn_ty));
            return Ok(Some(self.convert(closure, made_ty, Repr::F64, want, want_repr)));
        }
        if sym == "unscopables"
            && matches!(ot.inner(), Ty::Array(_) | Ty::Tuple(_) | Ty::OpenTuple(_))
        {
            let shape = match want.inner() {
                Ty::Shape(s)
                    if self.a.shapes.get(*s as usize).is_some_and(|sh| {
                        sh.null_proto && sh.fields.len() == crate::ty::ARRAY_UNSCOPABLES_KEYS.len()
                    }) =>
                {
                    Some(*s)
                }
                _ => self.a.shapes.iter().enumerate().find_map(|(idx, sh)| {
                    (sh.null_proto
                        && sh.fields.len() == crate::ty::ARRAY_UNSCOPABLES_KEYS.len()
                        && sh
                            .fields
                            .iter()
                            .zip(crate::ty::ARRAY_UNSCOPABLES_KEYS.iter())
                            .all(|(f, k)| f.name == *k && f.ty == Ty::Bool && !f.optional))
                    .then_some(idx as u32)
                }),
            };
            let Some(shape) = shape else {
                return Ok(None);
            };
            let fields = vec![Operand::Const(Const::Bool(true)); crate::ty::ARRAY_UNSCOPABLES_KEYS.len()];
            let made = RValue::Object {
                shape,
                fields,
                present: crate::mir::Presence::all(),
                spread: Vec::new(),
                on_stack: false,
            };
            return Ok(Some(self.convert(made, Ty::Shape(shape), Repr::F64, want, want_repr)));
        }
        if sym == "species" {
            let ok = match ot.inner() {
                Ty::Module(Dep::Builtin(mod_name)) => crate::ty::builtin_has_species(mod_name),
                Ty::Fn(ft) => ft.construct && crate::ty::builtin_ty_has_species(ft.ret.inner()),
                _ => false,
            };
            if ok {
                return Ok(Some(self.convert(RValue::Use(o), ot, or_, want, want_repr)));
            }
        }
        if sym == "hasInstance" {
            if let Ty::Module(Dep::Builtin(mod_name)) = ot.inner()
                && (crate::ty::builtin_ctor_instance(mod_name).is_some()
                    || matches!(*mod_name, "Array" | "String" | "Number" | "Boolean"))
            {
                let mod_name = *mod_name;
                let fn_ty = crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Bool);
                let func = format!("ts.builtin.{}.has_instance", sanitise(mod_name));
                if self.lifted.insert(func.clone()) {
                    self.record_fn_meta(&func, "[Symbol.hasInstance]", 1, crate::build::FnKind::Plain, None);
                    let saved = self.swap_out();
                    let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
                    let (_, params, _) = self.start_adapter_body(&func, &fn_ty, Ty::Undef, None);
                    let v = Operand::Copy(Place::Local(params[0]));
                    let (res_rv, res_ty, res_repr) = if mod_name == "Array" {
                        self.is_array_value(v, &Ty::Unknown)?
                    } else if matches!(mod_name, "Number" | "Boolean" | "String") {
                        (RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int)
                    } else if let Some(named) = crate::ty::builtin_ctor_instance(mod_name) {
                        self.instance_value_test(v, &Ty::Unknown, &named)?
                    } else {
                        (RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int)
                    };
                    let body = self.finish_adapter_body(res_rv, res_ty, res_repr, &fn_ty.ret);
                    self.unwind_entry = saved_unwind_entry;
                    self.swap_in(saved);
                    self.extra.push(body);
                }
                let closure = self.static_closure(func, crate::ty::FunctionKind::NonConstructor);
                let made_ty = Ty::Fn(Arc::new(fn_ty));
                return Ok(Some(self.convert(closure, made_ty, Repr::F64, want, want_repr)));
            }
            if let Ty::Fn(sig) = ot.inner().clone() {
                let fn_ty = crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Bool);
                if let Some(root) = crate::infer::class_constructed(&sig) {
                    let candidates: Vec<String> = self
                        .a
                        .class_order
                        .iter()
                        .filter(|c| {
                            self.a.classes.contains_key(*c)
                                && !self.a.unbuilt_classes.contains(*c)
                                && (**c == root
                                    || (crate::infer::Infer::derives_from(self.a, c, &root)
                                        && self.a.class_values.contains(*c)))
                        })
                        .cloned()
                        .collect();
                    if candidates.len() <= 1 {
                        let func = format!("ts.class.{}.has_instance", sanitise(&root));
                        if self.lifted.insert(func.clone()) {
                            self.record_fn_meta(&func, "[Symbol.hasInstance]", 1, crate::build::FnKind::Plain, None);
                            let saved = self.swap_out();
                            let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
                            let (_, params, _) = self.start_adapter_body(&func, &fn_ty, Ty::Undef, None);
                            let v = Operand::Copy(Place::Local(params[0]));
                            let (res_rv, res_ty, res_repr) = if let Some(cls) = candidates.into_iter().next() {
                                self.class_instance_test(v, Ty::Unknown, Repr::F64, cls)?
                            } else {
                                (RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int)
                            };
                            let body = self.finish_adapter_body(res_rv, res_ty, res_repr, &fn_ty.ret);
                            self.unwind_entry = saved_unwind_entry;
                            self.swap_in(saved);
                            self.extra.push(body);
                        }
                        let closure = self.static_closure(func, crate::ty::FunctionKind::NonConstructor);
                        let made_ty = Ty::Fn(Arc::new(fn_ty));
                        return Ok(Some(self.convert(closure, made_ty, Repr::F64, want, want_repr)));
                    }
                    let recv_ty = ot.inner().clone();
                    let (recv_rv, _, _) = self.convert(RValue::Use(o), ot, or_, &recv_ty, Repr::F64);
                    let captured = self.materialise(recv_rv, recv_ty.clone(), Repr::F64);
                    let env_shape = self.envs.len() as u32;
                    self.envs.push(vec![crate::mir::EnvSlot {
                        ll: "ptr",
                        ty: recv_ty.clone(),
                        cell: false,
                    }]);
                    let func = format!("ts.fn.has_instance.{env_shape}");
                    self.record_fn_meta(&func, "[Symbol.hasInstance]", 1, crate::build::FnKind::Plain, None);
                    let saved = self.swap_out();
                    let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
                    let (env, params, _) = self.start_adapter_body(&func, &fn_ty, Ty::Undef, Some(env_shape));
                    let v = Operand::Copy(Place::Local(params[0]));
                    let rhs_fn = self.into_temp(
                        RValue::Load(Place::Field {
                            base: env,
                            index: 0,
                            owner: FieldOwner::Env(env_shape),
                        }),
                        recv_ty,
                        Repr::F64,
                    );
                    let out = self.temp(Ty::Bool, Repr::Int);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
                    let join = self.fresh();
                    for cls in candidates {
                        let entry = self.constructor_entry_of(&cls);
                        let is = self.rt_call(
                            "ts_class_is",
                            vec![rhs_fn.clone(), Operand::Const(Const::FnRef(entry))],
                            Ty::Bool,
                            Repr::Int,
                        );
                        let is = self.into_temp(is, Ty::Bool, Repr::Int);
                        let (hit, next) = (self.fresh(), self.fresh());
                        self.terminate(Term::If { cond: is, then: hit, else_: next });
                        self.start(hit);
                        let (rv, _, _) = self.class_instance_test(v.clone(), Ty::Unknown, Repr::F64, cls)?;
                        self.emit(StmtKind::Assign(Place::Local(out), rv));
                        self.terminate(Term::Goto(join));
                        self.start(next);
                    }
                    self.terminate(Term::Goto(join));
                    self.start(join);
                    let body = self.finish_adapter_body(
                        RValue::Use(Operand::Copy(Place::Local(out))),
                        Ty::Bool,
                        Repr::Int,
                        &fn_ty.ret,
                    );
                    self.unwind_entry = saved_unwind_entry;
                    self.swap_in(saved);
                    self.extra.push(body);
                    let closure = RValue::Closure {
                        func,
                        env: vec![captured],
                        env_shape,
                        kind: ClosureKind::Fresh,
                        function_kind: crate::ty::FunctionKind::NonConstructor,
                    };
                    let made_ty = Ty::Fn(Arc::new(fn_ty));
                    return Ok(Some(self.convert(closure, made_ty, Repr::F64, want, want_repr)));
                }
                if sig.construct && !matches!(sig.ret.inner(), Ty::Any | Ty::Unknown | Ty::Error) {
                    let ret = sig.ret.inner().clone();
                    let func = format!("ts.ctor.has_instance.{}", self.extra.len());
                    self.record_fn_meta(&func, "[Symbol.hasInstance]", 1, crate::build::FnKind::Plain, None);
                    let saved = self.swap_out();
                    let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
                    let (_, params, _) = self.start_adapter_body(&func, &fn_ty, Ty::Undef, None);
                    let v = Operand::Copy(Place::Local(params[0]));
                    let (res_rv, res_ty, res_repr) = if matches!(ret, Ty::Array(_)) {
                        self.is_array_value(v, &Ty::Unknown)?
                    } else {
                        self.instance_value_test(v, &Ty::Unknown, &ret)?
                    };
                    let body = self.finish_adapter_body(res_rv, res_ty, res_repr, &fn_ty.ret);
                    self.unwind_entry = saved_unwind_entry;
                    self.swap_in(saved);
                    self.extra.push(body);
                    let closure = self.static_closure(func, crate::ty::FunctionKind::NonConstructor);
                    let made_ty = Ty::Fn(Arc::new(fn_ty));
                    return Ok(Some(self.convert(closure, made_ty, Repr::F64, want, want_repr)));
                }
                let func = "ts.fn.has_instance.false".to_string();
                if self.lifted.insert(func.clone()) {
                    self.record_fn_meta(&func, "[Symbol.hasInstance]", 1, crate::build::FnKind::Plain, None);
                    let saved = self.swap_out();
                    let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
                    let (_, _, _) = self.start_adapter_body(&func, &fn_ty, Ty::Undef, None);
                    let body = self.finish_adapter_body(
                        RValue::Use(Operand::Const(Const::Bool(false))),
                        Ty::Bool,
                        Repr::Int,
                        &fn_ty.ret,
                    );
                    self.unwind_entry = saved_unwind_entry;
                    self.swap_in(saved);
                    self.extra.push(body);
                }
                let closure = self.static_closure(func, crate::ty::FunctionKind::NonConstructor);
                let made_ty = Ty::Fn(Arc::new(fn_ty));
                return Ok(Some(self.convert(closure, made_ty, Repr::F64, want, want_repr)));
            }
        }
        Ok(None)
    }

    fn generic_class_has_instance(
        &mut self,
        file: FileId,
        decl_node: NodeId,
        want: &Ty,
        want_repr: Repr,
    ) -> R<(RValue, Ty, Repr)> {
        let fn_ty = crate::ty::FnTy::new(vec![Ty::Unknown], Ty::Bool);
        let func = format!("ts.generic_class.{file}.{}.has_instance", decl_node.index());
        if self.lifted.insert(func.clone()) {
            let mut targets: Vec<String> = self
                .a
                .class_declarations
                .iter()
                .filter(|(_, (f, n, _))| *f == file && *n == decl_node)
                .map(|(k, _)| k.clone())
                .filter(|k| self.a.classes.contains_key(k) && !self.a.unbuilt_classes.contains(k))
                .collect();
            targets.sort();
            self.record_fn_meta(&func, "[Symbol.hasInstance]", 1, crate::build::FnKind::Plain, None);
            let saved = self.swap_out();
            let saved_unwind_entry = std::mem::take(&mut self.unwind_entry);
            let (_, params, _) = self.start_adapter_body(&func, &fn_ty, Ty::Undef, None);
            let v = Operand::Copy(Place::Local(params[0]));
            let (res_rv, res_ty, res_repr) = if targets.is_empty() {
                (RValue::Use(Operand::Const(Const::Bool(false))), Ty::Bool, Repr::Int)
            } else if targets.len() == 1 {
                self.class_instance_test(v, Ty::Unknown, Repr::F64, targets.into_iter().next().unwrap())?
            } else {
                let out = self.temp(Ty::Bool, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(false)))));
                let join = self.fresh();
                for cls in targets {
                    let (rv, _, _) = self.class_instance_test(v.clone(), Ty::Unknown, Repr::F64, cls)?;
                    let hit = self.into_temp(rv, Ty::Bool, Repr::Int);
                    let (yes, next) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: hit, then: yes, else_: next });
                    self.start(yes);
                    self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(Operand::Const(Const::Bool(true)))));
                    self.terminate(Term::Goto(join));
                    self.start(next);
                }
                self.terminate(Term::Goto(join));
                self.start(join);
                (RValue::Use(Operand::Copy(Place::Local(out))), Ty::Bool, Repr::Int)
            };
            let body = self.finish_adapter_body(res_rv, res_ty, res_repr, &fn_ty.ret);
            self.unwind_entry = saved_unwind_entry;
            self.swap_in(saved);
            self.extra.push(body);
        }
        let closure = self.static_closure(func, crate::ty::FunctionKind::NonConstructor);
        let made_ty = Ty::Fn(Arc::new(fn_ty));
        Ok(self.convert(closure, made_ty, Repr::F64, want, want_repr))
    }
}

fn well_known_symbol_prop(e: &Expression<'_>) -> Option<&'static str> {
    let Expression::StaticMemberExpression(m) = e.without_parentheses() else {
        return None;
    };
    if !m.object.is_specific_id("Symbol") {
        return None;
    }
    match m.property.name.as_str() {
        "toStringTag" => Some("toStringTag"),
        "dispose" => Some("dispose"),
        "asyncDispose" => Some("asyncDispose"),
        "toPrimitive" => Some("toPrimitive"),
        "match" => Some("match"),
        "matchAll" => Some("matchAll"),
        "replace" => Some("replace"),
        "search" => Some("search"),
        "split" => Some("split"),
        "species" => Some("species"),
        "unscopables" => Some("unscopables"),
        "hasInstance" => Some("hasInstance"),
        _ => None,
    }
}
