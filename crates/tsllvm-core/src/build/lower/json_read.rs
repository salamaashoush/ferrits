//! `JSON.parse` at a type, which is `JSON.stringify` read backwards.
//!
//! `JSON.parse(text) as Config` says what the document is while the program is
//! being compiled. So the reader is emitted from `Config`, a call to the
//! runtime's cursor per token, and what it builds is the layout: a number goes
//! into its field rather than a cell behind a tag, an object is its layout
//! rather than a table, and no tag is tested afterwards because there was
//! never an `unknown`. A document the compiler can read, a literal or a
//! `const` holding one, is read here instead and leaves nothing to run.

use std::sync::Arc;
use super::super::*;

/// A document read while compiling. Numbers keep their text: `str::parse` is
/// correctly rounded, which is what JavaScript's reading of one is.
enum Doc {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Doc>),
    Obj(Vec<(String, Doc)>),
}

struct DocReader<'s> {
    bytes: &'s [u8],
    at: usize,
    depth: usize,
}

impl DocReader<'_> {
    fn skip(&mut self) {
        while self.at < self.bytes.len() && matches!(self.bytes[self.at], b' ' | b'\t' | b'\n' | b'\r') {
            self.at += 1;
        }
    }

    fn word(&mut self, word: &[u8]) -> Option<()> {
        self.bytes[self.at..].starts_with(word).then(|| self.at += word.len())
    }

    /// `None` for a string with an escape in it, which is left to the
    /// runtime's reader: its handling of a lone surrogate is node's and not
    /// `char`'s.
    fn string(&mut self) -> Option<String> {
        self.at += 1;
        let from = self.at;
        while *self.bytes.get(self.at)? != b'"' {
            if self.bytes[self.at] == b'\\' || self.bytes[self.at] < 0x20 { return None; }
            self.at += 1;
        }
        let text = std::str::from_utf8(&self.bytes[from..self.at]).ok()?.to_string();
        self.at += 1;
        Some(text)
    }

    fn number(&mut self) -> Option<f64> {
        let from = self.at;
        let digits = |r: &mut Self| { let s = r.at; while r.at < r.bytes.len() && r.bytes[r.at].is_ascii_digit() { r.at += 1; } r.at - s };
        if self.bytes.get(self.at) == Some(&b'-') { self.at += 1; }
        let lead = self.at;
        if digits(self) == 0 { return None; }
        if self.bytes[lead] == b'0' && self.at - lead > 1 { return None; }
        if self.bytes.get(self.at) == Some(&b'.') {
            self.at += 1;
            if digits(self) == 0 { return None; }
        }
        if matches!(self.bytes.get(self.at), Some(b'e' | b'E')) {
            self.at += 1;
            if matches!(self.bytes.get(self.at), Some(b'+' | b'-')) { self.at += 1; }
            if digits(self) == 0 { return None; }
        }
        std::str::from_utf8(&self.bytes[from..self.at]).ok()?.parse().ok()
    }

    fn value(&mut self) -> Option<Doc> {
        self.skip();
        match *self.bytes.get(self.at)? {
            b'n' => self.word(b"null").map(|()| Doc::Null),
            b't' => self.word(b"true").map(|()| Doc::Bool(true)),
            b'f' => self.word(b"false").map(|()| Doc::Bool(false)),
            b'"' => self.string().map(Doc::Str),
            b'-' | b'0'..=b'9' => self.number().map(Doc::Num),
            open @ (b'[' | b'{') => {
                self.at += 1;
                self.depth += 1;
                if self.depth > 512 { return None; }
                let close = if open == b'[' { b']' } else { b'}' };
                let mut items = Vec::new();
                let mut members = Vec::new();
                self.skip();
                if self.bytes.get(self.at) == Some(&close) {
                    self.at += 1;
                } else {
                    loop {
                        if open == b'{' {
                            self.skip();
                            if self.bytes.get(self.at) != Some(&b'"') { return None; }
                            let name = self.string()?;
                            self.skip();
                            if self.bytes.get(self.at) != Some(&b':') { return None; }
                            self.at += 1;
                            let value = self.value()?;
                            members.push((name, value));
                        } else {
                            items.push(self.value()?);
                        }
                        self.skip();
                        match *self.bytes.get(self.at)? {
                            b',' => self.at += 1,
                            c if c == close => { self.at += 1; break; }
                            _ => return None,
                        }
                    }
                }
                self.depth -= 1;
                Some(if open == b'[' { Doc::Arr(items) } else { Doc::Obj(members) })
            }
            _ => None,
        }
    }

    /// `None` for anything that is not a document this reads the way node
    /// does, which leaves it to the runtime's reader and node's own error.
    fn document(text: &str) -> Option<Doc> {
        let mut reader = DocReader { bytes: text.as_bytes(), at: 0, depth: 0 };
        let value = reader.value()?;
        reader.skip();
        (reader.at == reader.bytes.len()).then_some(value)
    }
}

impl<'a> Builder<'a> {
    /// The document of a `JSON.parse(document)` with nothing else passed.
    fn json_parse_call(&self, e: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
        let Expression::CallExpression(call) = e.without_parentheses() else { return None };
        let Expression::StaticMemberExpression(member) = call.callee.without_parentheses() else { return None };
        if call.optional || member.property.name != "parse" || call.arguments.len() != 1 { return None; }
        if self.global_name(&member.object).as_deref() != Some("JSON") { return None; }
        call.arguments[0].as_expression()
    }

    /// A document written where the compiler can read it: a literal, or a
    /// `const` bound to one.
    fn json_constant(&self, e: &'a Expression<'a>) -> Option<String> {
        match e.without_parentheses() {
            Expression::StringLiteral(s) => Some(s.value.to_string()),
            Expression::TemplateLiteral(t) if t.expressions.is_empty() => {
                t.quasis.first().and_then(|q| q.value.cooked.as_ref()).map(|c| c.to_string())
            }
            Expression::Identifier(id) => self.sym_of_ref(id).and_then(|s| self.a.const_str.get(&s).cloned()),
            _ => None,
        }
    }

    /// Which token a type is written as, where it is written as one: what a
    /// union of them is told apart by while it is read.
    fn json_token_kind(&self, t: &Ty) -> Option<i64> {
        Some(match t {
            Ty::Null => 0,
            Ty::Bool | Ty::BoolLit(_) => 1,
            Ty::Num | Ty::NumSet(_) => 2,
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => 3,
            Ty::Array(_) | Ty::Tuple(_) => 4,
            Ty::Dict(_) | Ty::Shape(_) | Ty::Union(_) => 5,
            _ => return None,
        })
    }

    /// The kinds of value a slot of this type can be read from, or `None`
    /// where any can, which is an `unknown`'s.
    fn json_kinds(&self, t: &Ty) -> Option<Vec<i64>> {
        let mut kinds = Vec::new();
        if t.nullish().is_some_and(|n| n.null) {
            kinds.push(0);
        }
        let members = match t.inner() {
            Ty::Unknown | Ty::Any => return None,
            Ty::Sum(u) if self.a.cell_sum == Some(*u) => return None,
            Ty::Sum(u) => self.a.sums[*u as usize].members.clone(),
            other => vec![other.clone()],
        };
        for member in &members {
            let kind = self.json_token_kind(member)?;
            if !kinds.contains(&kind) {
                kinds.push(kind);
            }
        }
        Some(kinds)
    }

    /// Whether a document can be read straight into this type.
    fn json_typed(&self, t: &Ty, seen: &mut Vec<u32>) -> bool {
        match t {
            Ty::Opt(inner, _) => self.json_typed(inner, seen),
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Num | Ty::NumSet(_) | Ty::Bool | Ty::BoolLit(_)
            | Ty::Null | Ty::Unknown | Ty::Any => true,
            Ty::Array(e) | Ty::Dict(e) => self.json_typed(e, seen),
            Ty::Tuple(items) => self.a.tuple_shape.contains_key(items.as_slice()) && items.iter().all(|i| self.json_typed(i, seen)),
            // A JSON document is what the generic reader builds as it is.
            Ty::Sum(u) if self.a.cell_sum == Some(*u) => true,
            Ty::Sum(u) => {
                let members = self.a.sums[*u as usize].members.clone();
                let mut kinds = Vec::new();
                members.iter().all(|m| {
                    let Some(kind) = self.json_token_kind(m) else { return false };
                    let fresh = !kinds.contains(&kind);
                    kinds.push(kind);
                    fresh && self.json_typed(m, seen)
                })
            }
            Ty::Union(u) => self.a.unions[*u as usize].members.iter().all(|(_, owner)| {
                matches!(owner, FieldOwner::Shape(i) if self.json_typed(&Ty::Shape(*i), seen))
            }),
            Ty::Shape(i) => {
                if seen.contains(i) { return true; }
                seen.push(*i);
                let Some(shape) = self.a.shapes.get(*i as usize) else { return false };
                !shape.iface
                    && shape.fields.len() <= 63
                    && shape.fields.iter().all(|f| f.name.len() < 1 << 14 && self.json_typed(&f.ty.clone(), seen))
            }
            _ => false,
        }
    }

    /// `JSON.parse(document)` where the type it is wanted at says what the
    /// document is, or `None` where this is not that.
    pub(in crate::build) fn json_parse_as(&mut self, e: &'a Expression<'a>, want: &Ty, wr: Repr) -> R<Option<(RValue, Ty, Repr)>> {
        let Some(document) = self.json_parse_call(e) else { return Ok(None) };
        if !matches!(want.inner(), Ty::Array(_) | Ty::Dict(_) | Ty::Shape(_) | Ty::Tuple(_) | Ty::Union(_))
            || !self.json_typed(want, &mut Vec::new())
        {
            return Ok(None);
        }
        if let Some(text) = self.json_constant(document)
            && let Some(doc) = DocReader::document(&text)
            && self.json_fits(&doc, want, &mut 0)
        {
            let value = self.json_written(&doc, want, wr)?;
            return Ok(Some((RValue::Use(value), want.clone(), wr)));
        }
        let (rv, ty, repr) = self.expr(document)?;
        let (rv, ty, repr) = self.convert(rv, ty, repr, &Ty::Str, Repr::F64);
        let text = self.materialise(rv, ty, repr);
        let cursor = self.rt_call("ts_json_read_begin", vec![text.clone()], Ty::Undef, Repr::F64);
        let cursor = self.into_temp(cursor, Ty::Undef, Repr::F64);
        let value = self.json_read(&cursor, want, wr)?;
        let end = self.rt_call("ts_json_read_end", vec![cursor, text], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(end));
        Ok(Some((RValue::Use(value), want.clone(), wr)))
    }

    /// Whether a document read while compiling is the type, which is what the
    /// emitted reader would ask of it a token at a time. One that is not is
    /// left to that reader, so it stops where and how it would have anyway.
    fn json_fits(&self, doc: &Doc, want: &Ty, budget: &mut usize) -> bool {
        *budget += 1;
        if *budget > 4096 { return false; }
        if let Doc::Null = doc { return want.nullish().is_some_and(|n| n.null); }
        match (doc, want.inner()) {
            (Doc::Str(_), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) => true,
            (Doc::Num(_), Ty::Num | Ty::NumSet(_)) => true,
            (Doc::Bool(_), Ty::Bool | Ty::BoolLit(_)) => true,
            (Doc::Arr(items), Ty::Array(e)) => items.iter().all(|i| self.json_fits(i, e, budget)),
            (Doc::Obj(members), Ty::Dict(e)) => members.iter().all(|(_, v)| self.json_fits(v, e, budget)),
            (Doc::Obj(members), Ty::Shape(i)) if self.a.shapes[*i as usize].fields.len() <= 32 => {
                let fields = &self.a.shapes[*i as usize].fields;
                // A member the layout does not declare is the emitted
                // reader's to keep, where the layout keeps them.
                let kept = self.a.shapes[*i as usize].open;
                if kept && members.iter().any(|(name, _)| !fields.iter().any(|f| f.name == *name)) {
                    return false;
                }
                fields.iter().all(|f| {
                    match members.iter().rev().find(|(name, _)| *name == f.name) {
                        Some((_, value)) => self.json_fits(value, &f.ty, budget),
                        None => f.may_be_absent(),
                    }
                })
            }
            _ => false,
        }
    }

    /// The value a document read while compiling is, written as the program
    /// would have written it: there is nothing left of the parse to run.
    fn json_written(&mut self, doc: &Doc, want: &Ty, wr: Repr) -> R<Operand> {
        let inner = want.inner().clone();
        let (rv, ty, repr) = match (doc, &inner) {
            (Doc::Null, _) => (RValue::Use(Operand::Const(Const::Null)), Ty::Null, Repr::F64),
            (Doc::Str(s), _) => (RValue::Use(Operand::Const(Const::Str(self.intern(s)))), Ty::Str, Repr::F64),
            (Doc::Bool(b), _) => (RValue::Use(Operand::Const(Const::Bool(*b))), Ty::Bool, Repr::Int),
            (Doc::Num(n), _) => (RValue::Use(Operand::Const(Const::F64(n.to_bits()))), Ty::Num, Repr::F64),
            (Doc::Arr(items), Ty::Array(elem)) => {
                let repr = self.elem_r(elem);
                let mut values = Vec::with_capacity(items.len());
                for item in items {
                    values.push(self.json_written(item, elem, repr)?);
                }
                (RValue::Array { elem: (**elem).clone(), elem_repr: repr, items: values, on_stack: false }, inner.clone(), Repr::F64)
            }
            (Doc::Obj(members), Ty::Dict(elem)) => {
                let record = self.dict_new(elem, inner.clone());
                let record = self.into_temp(record, inner.clone(), Repr::F64);
                for (name, value) in members {
                    let value = self.json_written(value, elem, Repr::F64)?;
                    let key = Operand::Const(Const::Str(self.intern(name)));
                    self.dict_set(record.clone(), key, value);
                }
                (RValue::Use(record), inner.clone(), Repr::F64)
            }
            (Doc::Obj(members), Ty::Shape(shape)) => {
                let layout = self.a.shapes[*shape as usize].fields.clone();
                let mut fields = Vec::with_capacity(layout.len());
                let mut present = crate::mir::Presence::default();
                for (index, field) in layout.iter().enumerate() {
                    fields.push(match members.iter().rev().find(|(name, _)| *name == field.name) {
                        Some((_, value)) => {
                            present.set(index);
                            self.json_written(value, &field.ty, field.repr)?
                        }
                        None => zero_of(&field.ty, field.repr),
                    });
                }
                if self.a.shapes[*shape as usize].ordered {
                    let mut steps = Vec::new();
                    for (name, _) in members {
                        if let Some(at) = layout.iter().position(|f| &f.name == name) {
                            let step = crate::mir::LogStep::Key(at as u32);
                            if !steps.contains(&step) {
                                steps.push(step);
                            }
                        }
                    }
                    present.log = Some(steps);
                }
                (RValue::Object { shape: *shape, fields, present, spread: Vec::new(), on_stack: false }, inner.clone(), Repr::F64)
            }
            _ => return err(self.file, self.span, "this document is not the type it is read at"),
        };
        let (rv, ty, repr) = self.convert(rv, ty, repr, want, wr);
        Ok(self.materialise(rv, ty, repr))
    }

    /// One value off the cursor, at the type that says what it is.
    fn json_read(&mut self, cursor: &Operand, want: &Ty, wr: Repr) -> R<Operand> {
        if want.nullish().is_some_and(|n| n.null) {
            let out = self.temp(want.clone(), wr);
            let null = self.rt_call("ts_json_read_null", vec![cursor.clone()], Ty::Bool, Repr::Int);
            let null = self.into_temp(null, Ty::Bool, Repr::Int);
            let (absent, held, join) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: null, then: absent, else_: held });
            self.start(absent);
            let (rv, _, _) = self.convert(RValue::Use(Operand::Const(Const::Null)), Ty::Null, Repr::F64, want, wr);
            self.emit(StmtKind::Assign(Place::Local(out), rv));
            self.terminate(Term::Goto(join));
            self.start(held);
            let value = self.json_read_held(cursor, want, wr)?;
            self.emit(StmtKind::Assign(Place::Local(out), RValue::Use(value)));
            self.terminate(Term::Goto(join));
            self.start(join);
            return Ok(Operand::Copy(Place::Local(out)));
        }
        self.json_read_held(cursor, want, wr)
    }

    fn json_read_held(&mut self, cursor: &Operand, want: &Ty, wr: Repr) -> R<Operand> {
        let inner = want.inner().clone();
        let at = vec![cursor.clone()];
        let (rv, ty, repr) = match &inner {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => (self.rt_call("ts_json_read_str", at, Ty::Str, Repr::F64), Ty::Str, Repr::F64),
            Ty::Num | Ty::NumSet(_) => (self.rt_call("ts_json_read_num", at, Ty::Num, Repr::F64), Ty::Num, Repr::F64),
            Ty::Bool | Ty::BoolLit(_) => (self.rt_call("ts_json_read_bool", at, Ty::Bool, Repr::Int), Ty::Bool, Repr::Int),
            Ty::Array(elem) => {
                let repr = self.elem_r(elem);
                let out = self.into_temp(RValue::Array { elem: (**elem).clone(), elem_repr: repr, items: Vec::new(), on_stack: false }, inner.clone(), Repr::F64);
                let more = self.temp(Ty::Bool, Repr::Int);
                let first = self.rt_call("ts_json_read_arr", at, Ty::Bool, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(more), first));
                let (head, body, exit) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::Goto(head));
                self.start(head);
                self.terminate(Term::If { cond: Operand::Copy(Place::Local(more)), then: body, else_: exit });
                self.start(body);
                let value = self.json_read(cursor, elem, repr)?;
                self.push_array(&out, value, elem, repr);
                let next = self.rt_call("ts_json_read_arr_next", vec![cursor.clone()], Ty::Bool, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(more), next));
                self.terminate(Term::Goto(head));
                self.start(exit);
                (RValue::Use(out), inner.clone(), Repr::F64)
            }
            Ty::Dict(elem) => {
                let record = self.dict_new(elem, inner.clone());
                let record = self.into_temp(record, inner.clone(), Repr::F64);
                let name = self.temp(Ty::Str.opt(), Repr::F64);
                let first = self.rt_call("ts_json_read_name", vec![cursor.clone(), Operand::Const(Const::Int(1))], Ty::Str.opt(), Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(name), first));
                let (head, body, exit) = (self.fresh(), self.fresh(), self.fresh());
                self.terminate(Term::Goto(head));
                self.start(head);
                let here = self.into_temp(RValue::Binary(BinOp::Ne, Operand::Copy(Place::Local(name)), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
                self.terminate(Term::If { cond: here, then: body, else_: exit });
                self.start(body);
                let (key, _, _) = self.convert(RValue::Use(Operand::Copy(Place::Local(name))), Ty::Str.opt(), Repr::F64, &Ty::Str, Repr::F64);
                let key = self.into_temp(key, Ty::Str, Repr::F64);
                // A value of a kind the record's type does not hold is kept as
                // the document's own, poisoned, and stops where it is read:
                // node keeps it and throws where it is used, or never.
                let stored = self.fresh();
                if let Some(kinds) = self.json_kinds(elem) {
                    let kind = self.rt_call("ts_json_read_kind", vec![cursor.clone()], Ty::Num, Repr::Int);
                    let kind = self.into_temp(kind, Ty::Num, Repr::Int);
                    let (fits, other) = (self.fresh(), self.fresh());
                    self.terminate(Term::Switch {
                        scrutinee: kind,
                        arms: kinds.into_iter().map(|k| (Const::Int(k), fits)).collect(),
                        default: other,
                    });
                    self.start(other);
                    let cell = self.rt_call("ts_json_read_unknown", vec![cursor.clone()], Ty::Unknown, Repr::F64);
                    let cell = self.into_temp(cell, Ty::Unknown, Repr::F64);
                    let poison = self.rt_call("ts_map_poison_str", vec![record.clone(), key.clone(), cell], Ty::Void, Repr::Int);
                    self.emit(StmtKind::Eval(poison));
                    self.terminate(Term::Goto(stored));
                    self.start(fits);
                }
                let value = self.json_read(cursor, elem, Repr::F64)?;
                self.dict_set(record.clone(), key, value);
                self.terminate(Term::Goto(stored));
                self.start(stored);
                let next = self.rt_call("ts_json_read_name", vec![cursor.clone(), Operand::Const(Const::Int(0))], Ty::Str.opt(), Repr::F64);
                self.emit(StmtKind::Assign(Place::Local(name), next));
                self.terminate(Term::Goto(head));
                self.start(exit);
                (RValue::Use(record), inner.clone(), Repr::F64)
            }
            Ty::Shape(shape) => {
                let reader = self.layout_reader(*shape, true)?;
                (self.user_call(reader, at, inner.clone(), Repr::F64), inner.clone(), Repr::F64)
            }
            Ty::Unknown => (self.rt_call("ts_json_read_unknown", at, Ty::Unknown, Repr::F64), Ty::Unknown, Repr::F64),
            Ty::Sum(sum) if self.a.cell_sum == Some(*sum) => {
                (self.rt_call("ts_json_read_unknown", at, inner.clone(), Repr::F64), inner.clone(), Repr::F64)
            }
            Ty::Null => {
                let null = self.rt_call("ts_json_read_null", at, Ty::Bool, Repr::Int);
                let null = self.into_temp(null, Ty::Bool, Repr::Int);
                let (is, other) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: null, then: is, else_: other });
                self.start(other);
                self.json_mismatch(cursor);
                self.start(is);
                (RValue::Use(Operand::Const(Const::Null)), Ty::Null, Repr::F64)
            }
            Ty::Tuple(items) => {
                let Some(&shape) = self.a.tuple_shape.get(items.as_slice()) else {
                    return err(self.file, self.span, "this tuple type has no layout");
                };
                let more = self.temp(Ty::Bool, Repr::Int);
                let first = self.rt_call("ts_json_read_arr", at, Ty::Bool, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(more), first));
                let count = self.temp(Ty::Num, Repr::Int);
                self.emit(StmtKind::Assign(Place::Local(count), RValue::Use(Operand::Const(Const::Int(0)))));
                let required = items.required_count();
                let mut fields = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    let slot = self.temp(item.clone(), Repr::F64);
                    let (present, absent, join) = (self.fresh(), self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: Operand::Copy(Place::Local(more)), then: present, else_: absent });
                    self.start(present);
                    let value = self.json_read(cursor, item, Repr::F64)?;
                    self.emit(StmtKind::Assign(Place::Local(slot), RValue::Use(value)));
                    self.emit(StmtKind::Assign(Place::Local(count), RValue::Use(Operand::Const(Const::Int(index as i64 + 1)))));
                    let next = self.rt_call("ts_json_read_arr_next", vec![cursor.clone()], Ty::Bool, Repr::Int);
                    self.emit(StmtKind::Assign(Place::Local(more), next));
                    self.terminate(Term::Goto(join));
                    self.start(absent);
                    if index < required {
                        self.json_mismatch(cursor);
                    } else {
                        let (rv, _, _) = self.convert(RValue::Use(Operand::Const(Const::Undef)), Ty::Undef, Repr::F64, item, Repr::F64);
                        self.emit(StmtKind::Assign(Place::Local(slot), rv));
                        self.terminate(Term::Goto(join));
                    }
                    self.start(join);
                    fields.push(Operand::Copy(Place::Local(slot)));
                }
                let rest = self.rt_call("ts_json_read_arr_rest", vec![cursor.clone(), Operand::Copy(Place::Local(more))], Ty::Void, Repr::Int);
                self.emit(StmtKind::Eval(rest));
                (RValue::Tuple { shape, items: fields, length: Operand::Copy(Place::Local(count)), on_stack: false }, inner.clone(), Repr::F64)
            }
            Ty::Sum(sum) => {
                let members = self.a.sums[*sum as usize].members.clone();
                let kind = self.rt_call("ts_json_read_kind", at, Ty::Num, Repr::Int);
                let kind = self.into_temp(kind, Ty::Num, Repr::Int);
                let out = self.temp(inner.clone(), Repr::F64);
                let (join, other) = (self.fresh(), self.fresh());
                let mut arms = Vec::new();
                for member in &members {
                    let Some(token) = self.json_token_kind(member) else { continue };
                    arms.push((Const::Int(token), self.fresh(), member.clone()));
                }
                self.terminate(Term::Switch {
                    scrutinee: kind,
                    arms: arms.iter().map(|(token, block, _)| (token.clone(), *block)).collect(),
                    default: other,
                });
                for (_, block, member) in arms {
                    self.start(block);
                    let repr = if member.is_bool() { Repr::Int } else { Repr::F64 };
                    let value = self.json_read_held(cursor, &member, repr)?;
                    let (rv, _, _) = self.convert(RValue::Use(value), member, repr, &inner, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                }
                self.start(other);
                self.json_mismatch(cursor);
                self.start(join);
                (RValue::Use(Operand::Copy(Place::Local(out))), inner.clone(), Repr::F64)
            }
            Ty::Union(union) => {
                let info = self.a.unions[*union as usize].clone();
                let name = Operand::Const(Const::Str(self.intern(&info.tag)));
                let tag = if info.numeric {
                    let tag = self.rt_call("ts_json_read_tag_num", vec![cursor.clone(), name], Ty::Num, Repr::F64);
                    self.into_temp(tag, Ty::Num, Repr::F64)
                } else {
                    let tag = self.rt_call("ts_json_read_tag", vec![cursor.clone(), name], Ty::Str.opt(), Repr::F64);
                    let tag = self.into_temp(tag, Ty::Str.opt(), Repr::F64);
                    let here = self.into_temp(RValue::Binary(BinOp::Ne, tag.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
                    let (found, none) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: here, then: found, else_: none });
                    self.start(none);
                    self.json_mismatch(cursor);
                    self.start(found);
                    let (held, _, _) = self.convert(RValue::Use(tag), Ty::Str.opt(), Repr::F64, &Ty::Str, Repr::F64);
                    self.into_temp(held, Ty::Str, Repr::F64)
                };
                let out = self.temp(inner.clone(), Repr::F64);
                let join = self.fresh();
                for (literal, owner) in &info.members {
                    let FieldOwner::Shape(shape) = owner else { continue };
                    let same = if info.numeric {
                        let Ok(number) = literal.parse::<f64>() else { continue };
                        RValue::Binary(BinOp::Eq, tag.clone(), Operand::Const(Const::F64(number.to_bits())))
                    } else {
                        let literal = Operand::Const(Const::Str(self.intern(literal)));
                        self.rt_call("ts_str_eq", vec![tag.clone(), literal], Ty::Bool, Repr::Int)
                    };
                    let same = self.into_temp(same, Ty::Bool, Repr::Int);
                    let (is, next) = (self.fresh(), self.fresh());
                    self.terminate(Term::If { cond: same, then: is, else_: next });
                    self.start(is);
                    let reader = self.layout_reader(*shape, true)?;
                    let member = self.a.shape_ty(*shape);
                    let built = self.user_call(reader, vec![cursor.clone()], member.clone(), Repr::F64);
                    let built = self.into_temp(built, member.clone(), Repr::F64);
                    let (rv, _, _) = self.convert(RValue::Use(built), member, Repr::F64, &inner, Repr::F64);
                    self.emit(StmtKind::Assign(Place::Local(out), rv));
                    self.terminate(Term::Goto(join));
                    self.start(next);
                }
                self.json_mismatch(cursor);
                self.start(join);
                (RValue::Use(Operand::Copy(Place::Local(out))), inner.clone(), Repr::F64)
            }
            _ => return err(self.file, self.span, "`JSON.parse` has no reader for this type"),
        };
        let (rv, ty, repr) = self.convert(rv, ty, repr, want, wr);
        Ok(self.materialise(rv, ty, repr))
    }

    /// `JSON.parse(text, reviver)`: the document read as it always is, and then
    /// every value in it handed to the program's function from the leaves up,
    /// which is the standard's `InternalizeJSONProperty`. What it answers takes
    /// the value's place, and `undefined` takes the property away.
    pub(in crate::build) fn json_parse_revived(&mut self, text: Operand, reviver: &'a Expression<'a>) -> R<(RValue, Ty, Repr)> {
        let reviver_ty = self.node_ty(reviver.node_id());
        if matches!(reviver_ty.inner(), Ty::Undef | Ty::Null) {
            let (rv, ty, repr) = self.expr(reviver)?;
            let _ = self.materialise(rv, ty, repr);
            return Ok((
                self.rt_call("ts_json_parse", vec![text], Ty::Unknown, Repr::F64),
                Ty::Unknown,
                Repr::F64,
            ));
        }
        let takes_ctx = matches!(reviver_ty.inner(), Ty::Fn(f) if f.params.len() >= 3);
        let signature = match (takes_ctx, self.a.json_reviver_ctx_shape) {
            (true, Some(ctx_shape)) => crate::api::json::holder_callback_with_ctx(ctx_shape),
            _ => crate::api::json::holder_callback(),
        };
        if reviver_ty.is_opt() || matches!(reviver_ty.inner(), Ty::Unknown | Ty::Any) {
            let (rv, ty, repr) = self.expr(reviver)?;
            let rev_op = self.materialise(rv, ty.clone(), repr);
            let out = self.temp(Ty::Unknown, Repr::F64);
            let absent = self.is_nullish(rev_op.clone(), &ty);
            let (plain_bb, rev_bb, join_bb) = (self.fresh(), self.fresh(), self.fresh());
            self.terminate(Term::If { cond: absent, then: plain_bb, else_: rev_bb });
            self.start(plain_bb);
            let parsed = self.rt_call("ts_json_parse", vec![text.clone()], Ty::Unknown, Repr::F64);
            self.emit(StmtKind::Assign(Place::Local(out), parsed));
            self.terminate(Term::Goto(join_bb));
            self.start(rev_bb);
            let (unwrapped, ut, ur) = if ty.is_opt() {
                let (u, ur) = self.payload_of(rev_op, &ty, repr);
                (u, ty.inner().clone(), ur)
            } else {
                (rev_op, ty, repr)
            };
            let (crv, ct, cr) = self.convert(RValue::Use(unwrapped), ut, ur, &signature, Repr::F64);
            let rev_fn = self.materialise(crv, ct, cr);
            let (revived, _, _) = self.json_parse_with_reviver(text, rev_fn, takes_ctx, &signature)?;
            self.emit(StmtKind::Assign(Place::Local(out), revived));
            self.terminate(Term::Goto(join_bb));
            self.start(join_bb);
            return Ok((RValue::Use(Operand::Copy(Place::Local(out))), Ty::Unknown, Repr::F64));
        }
        let (rv, ty, repr) = self.expr_as(reviver, &signature, Repr::F64)?;
        let rev_fn = self.materialise(rv, ty, repr);
        self.json_parse_with_reviver(text, rev_fn, takes_ctx, &signature)
    }

    fn json_parse_with_reviver(
        &mut self,
        text: Operand,
        reviver: Operand,
        takes_ctx: bool,
        signature: &Ty,
    ) -> R<(RValue, Ty, Repr)> {
        if takes_ctx
            && let Some(ctx_shape) = self.a.json_reviver_ctx_shape
        {
            let slots = Ty::Array(Arc::new(Ty::Unknown));
            let pair = self.rt_call("ts_json_parse_sources", vec![text], slots.clone(), Repr::F64);
            let pair = self.into_temp(pair, slots, Repr::F64);
            let base = pair.local().expect("`into_temp` answers a local");
            let root = self.into_temp(
                RValue::Load(Place::Index { base, index: Box::new(Operand::Const(Const::Int(0))) }),
                Ty::Unknown,
                Repr::F64,
            );
            let root_src = self.into_temp(
                RValue::Load(Place::Index { base, index: Box::new(Operand::Const(Const::Int(1))) }),
                Ty::Unknown,
                Repr::F64,
            );
            let walk = self.json_reviver_ctx_walk(signature, ctx_shape)?;
            let key = Operand::Const(Const::Str(self.intern("")));
            let table = Ty::Dict(Arc::new(Ty::Unknown));
            let wrapper = self.dict_new(&Ty::Unknown, table.clone());
            let wrapper = self.into_temp(wrapper, table.clone(), Repr::F64);
            self.dict_set(wrapper.clone(), key.clone(), root.clone());
            let (holder, _, _) = self.convert(RValue::Use(wrapper), table, Repr::F64, &Ty::Unknown, Repr::F64);
            let holder = self.into_temp(holder, Ty::Unknown, Repr::F64);
            return Ok((
                self.user_call(walk, vec![root, key, reviver, holder, root_src], Ty::Unknown, Repr::F64),
                Ty::Unknown,
                Repr::F64,
            ));
        }
        let root = self.rt_call("ts_json_parse", vec![text], Ty::Unknown, Repr::F64);
        let root = self.into_temp(root, Ty::Unknown, Repr::F64);
        let walk = self.json_reviver_walk(signature)?;
        let key = Operand::Const(Const::Str(self.intern("")));
        // The root has a holder too, which the specification makes for it: an
        // object whose one property, named by the empty string, is the root.
        let table = Ty::Dict(Arc::new(Ty::Unknown));
        let wrapper = self.dict_new(&Ty::Unknown, table.clone());
        let wrapper = self.into_temp(wrapper, table.clone(), Repr::F64);
        self.dict_set(wrapper.clone(), key.clone(), root.clone());
        let (holder, _, _) = self.convert(RValue::Use(wrapper), table, Repr::F64, &Ty::Unknown, Repr::F64);
        let holder = self.into_temp(holder, Ty::Unknown, Repr::F64);
        Ok((self.user_call(walk, vec![root, key, reviver, holder], Ty::Unknown, Repr::F64), Ty::Unknown, Repr::F64))
    }

    fn json_reviver_ctx_walk(&mut self, signature: &Ty, ctx_shape: u32) -> R<String> {
        if let Some(name) = &self.json_reviver_ctx {
            return Ok(name.clone());
        }
        let name = "ts.json.revive.ctx".to_string();
        self.json_reviver_ctx = Some(name.clone());
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Unknown, Repr::F64));
        let value = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key = self.body.new_local(Ty::Str, Repr::F64, None);
        let reviver = self.body.new_local(signature.clone(), Repr::F64, None);
        let holder = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let src = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([value, key, reviver, holder, src]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = self.json_reviver_ctx_body(&name, value, key, reviver, holder, src, ctx_shape);
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    fn json_reviver_ctx_body(
        &mut self,
        name: &str,
        value: LocalId,
        key: LocalId,
        reviver: LocalId,
        holder: LocalId,
        src: LocalId,
        ctx_shape: u32,
    ) -> R<()> {
        let held = Operand::Copy(Place::Local(value));
        let reviver = Operand::Copy(Place::Local(reviver));
        let src_op = Operand::Copy(Place::Local(src));
        let slots = Ty::Array(Arc::new(Ty::Unknown));
        let table = Ty::Dict(Arc::new(Ty::Unknown));
        let (array, other, record, call) = (self.fresh(), self.fresh(), self.fresh(), self.fresh());
        let Some(is_array) = self.narrow_test(&held, &Ty::Unknown, &slots) else {
            return err(self.file, self.span, "this program's `unknown` has no array for a reviver to walk");
        };
        self.terminate(Term::If { cond: is_array, then: array, else_: other });

        self.start(array);
        let items = self.rt_call("ts_unknown_array", vec![held.clone()], slots.clone(), Repr::F64);
        let items = self.into_temp(items, slots, Repr::F64);
        let base = items.local().expect("`into_temp` answers a local");
        self.each_index(&items, |b, index| {
            let item = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index.clone()) }), Ty::Unknown, Repr::F64);
            let child_src = b.rt_call("ts_json_src_at", vec![src_op.clone(), index.clone()], Ty::Unknown, Repr::F64);
            let child_src = b.into_temp(child_src, Ty::Unknown, Repr::F64);
            let at = b.rt_call("ts_int_to_str", vec![index.clone()], Ty::Str, Repr::F64);
            let at = b.into_temp(at, Ty::Str, Repr::F64);
            let revived = b.user_call(
                name.to_string(),
                vec![item, at, reviver.clone(), held.clone(), child_src],
                Ty::Unknown,
                Repr::F64,
            );
            let revived = b.into_temp(revived, Ty::Unknown, Repr::F64);
            b.emit(StmtKind::Assign(Place::Index { base, index: Box::new(index) }, RValue::Use(revived)));
            Ok(())
        })?;
        self.terminate(Term::Goto(call));

        self.start(other);
        let Some(is_record) = self.narrow_test(&held, &Ty::Unknown, &table) else {
            return err(self.file, self.span, "this program's `unknown` has no record for a reviver to walk");
        };
        self.terminate(Term::If { cond: is_record, then: record, else_: call });

        self.start(record);
        let members = self.rt_call("ts_unknown_record", vec![held.clone()], table.clone(), Repr::F64);
        let members = self.into_temp(members, table, Repr::F64);
        let names = Ty::Array(Arc::new(Ty::Str));
        let keys = self.rt_call("ts_record_keys", vec![members.clone()], names.clone(), Repr::F64);
        let keys = self.into_temp(keys, names, Repr::F64);
        let key_base = keys.local().expect("`into_temp` answers a local");
        self.each_index(&keys, |b, index| {
            let at = b.into_temp(RValue::Load(Place::Index { base: key_base, index: Box::new(index) }), Ty::Str, Repr::F64);
            let item = b.dict_get(members.clone(), at.clone(), &Ty::Unknown, Ty::Unknown, Repr::F64);
            let item = b.into_temp(item, Ty::Unknown, Repr::F64);
            let child_src = b.rt_call("ts_json_src_get", vec![src_op.clone(), at.clone()], Ty::Unknown, Repr::F64);
            let child_src = b.into_temp(child_src, Ty::Unknown, Repr::F64);
            let revived = b.user_call(
                name.to_string(),
                vec![item, at.clone(), reviver.clone(), held.clone(), child_src],
                Ty::Unknown,
                Repr::F64,
            );
            let revived = b.into_temp(revived, Ty::Unknown, Repr::F64);
            let gone = b.into_temp(RValue::Binary(BinOp::Eq, revived.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
            let (remove, keep, next) = (b.fresh(), b.fresh(), b.fresh());
            b.terminate(Term::If { cond: gone, then: remove, else_: keep });
            b.start(remove);
            let removed = b.rt_call("ts_map_delete", vec![members.clone(), Operand::Const(Const::F64(0)), at.clone()], Ty::Bool, Repr::Int);
            b.emit(StmtKind::Eval(removed));
            b.terminate(Term::Goto(next));
            b.start(keep);
            b.dict_set(members.clone(), at, revived);
            b.terminate(Term::Goto(next));
            b.start(next);
            Ok(())
        })?;
        self.terminate(Term::Goto(call));

        self.start(call);
        let opt_str = Ty::Str.opt_with(crate::ty::Nullish::UNDEF);
        let src_str = self.rt_call("ts_json_src_str", vec![src_op], opt_str.clone(), Repr::F64);
        let src_str = self.into_temp(src_str, opt_str, Repr::F64);
        let has_src = self.into_temp(
            RValue::Binary(BinOp::Ne, src_str.clone(), Operand::Const(Const::Undef)),
            Ty::Bool,
            Repr::Int,
        );
        let ctx_ty = Ty::Shape(ctx_shape);
        let ctx = self.temp(ctx_ty, Repr::F64);
        let (with_src, no_src, invoke) = (self.fresh(), self.fresh(), self.fresh());
        self.terminate(Term::If { cond: has_src, then: with_src, else_: no_src });

        self.start(with_src);
        self.emit(StmtKind::Assign(
            Place::Local(ctx),
            RValue::Object {
                shape: ctx_shape,
                fields: vec![src_str],
                on_stack: false,
                present: Presence::all(),
                spread: Vec::new(),
            },
        ));
        self.terminate(Term::Goto(invoke));

        self.start(no_src);
        self.emit(StmtKind::Assign(
            Place::Local(ctx),
            RValue::Object {
                shape: ctx_shape,
                fields: vec![Operand::Const(Const::Undef)],
                on_stack: false,
                present: Presence::default(),
                spread: Vec::new(),
            },
        ));
        self.terminate(Term::Goto(invoke));

        self.start(invoke);
        let answer = self.closure_call(
            Callee::Closure(reviver),
            vec![
                Operand::Copy(Place::Local(holder)),
                Operand::Copy(Place::Local(key)),
                held,
                Operand::Copy(Place::Local(ctx)),
            ],
            3,
            Ty::Unknown,
            Repr::F64,
        );
        let answer = self.into_temp(answer, Ty::Unknown, Repr::F64);
        self.terminate(Term::Return(Some(answer)));
        Ok(())
    }

    fn json_reviver_walk(&mut self, signature: &Ty) -> R<String> {
        if let Some(name) = &self.json_reviver { return Ok(name.clone()); }
        let name = "ts.json.revive".to_string();
        self.json_reviver = Some(name.clone());
        let saved = self.swap_out();
        self.body = Body::new(name.clone(), (Ty::Unknown, Repr::F64));
        let value = self.body.new_local(Ty::Unknown, Repr::F64, None);
        let key = self.body.new_local(Ty::Str, Repr::F64, None);
        let reviver = self.body.new_local(signature.clone(), Repr::F64, None);
        let holder = self.body.new_local(Ty::Unknown, Repr::F64, None);
        self.body.params.extend([value, key, reviver, holder]);
        let entry = self.fresh();
        self.start_entry(entry);
        let built = self.json_reviver_body(&name, value, key, reviver, holder);
        let body = std::mem::replace(&mut self.body, Body::new(String::new(), (Ty::Void, Repr::Int)));
        self.swap_in(saved);
        built?;
        self.extra.push(body);
        Ok(name)
    }

    fn json_reviver_body(&mut self, name: &str, value: LocalId, key: LocalId, reviver: LocalId, holder: LocalId) -> R<()> {
        let held = Operand::Copy(Place::Local(value));
        let reviver = Operand::Copy(Place::Local(reviver));
        let slots = Ty::Array(Arc::new(Ty::Unknown));
        let table = Ty::Dict(Arc::new(Ty::Unknown));
        let (array, other, record, call) = (self.fresh(), self.fresh(), self.fresh(), self.fresh());
        let Some(is_array) = self.narrow_test(&held, &Ty::Unknown, &slots) else {
            return err(self.file, self.span, "this program's `unknown` has no array for a reviver to walk");
        };
        self.terminate(Term::If { cond: is_array, then: array, else_: other });

        self.start(array);
        let items = self.rt_call("ts_unknown_array", vec![held.clone()], slots.clone(), Repr::F64);
        let items = self.into_temp(items, slots, Repr::F64);
        let base = items.local().expect("`into_temp` answers a local");
        self.each_index(&items, |b, index| {
            let item = b.into_temp(RValue::Load(Place::Index { base, index: Box::new(index.clone()) }), Ty::Unknown, Repr::F64);
            let at = b.rt_call("ts_int_to_str", vec![index.clone()], Ty::Str, Repr::F64);
            let at = b.into_temp(at, Ty::Str, Repr::F64);
            let revived = b.user_call(name.to_string(), vec![item, at, reviver.clone(), held.clone()], Ty::Unknown, Repr::F64);
            let revived = b.into_temp(revived, Ty::Unknown, Repr::F64);
            b.emit(StmtKind::Assign(Place::Index { base, index: Box::new(index) }, RValue::Use(revived)));
            Ok(())
        })?;
        self.terminate(Term::Goto(call));

        self.start(other);
        let Some(is_record) = self.narrow_test(&held, &Ty::Unknown, &table) else {
            return err(self.file, self.span, "this program's `unknown` has no record for a reviver to walk");
        };
        self.terminate(Term::If { cond: is_record, then: record, else_: call });

        self.start(record);
        let members = self.rt_call("ts_unknown_record", vec![held.clone()], table.clone(), Repr::F64);
        let members = self.into_temp(members, table, Repr::F64);
        let names = Ty::Array(Arc::new(Ty::Str));
        let keys = self.rt_call("ts_record_keys", vec![members.clone()], names.clone(), Repr::F64);
        let keys = self.into_temp(keys, names, Repr::F64);
        let key_base = keys.local().expect("`into_temp` answers a local");
        self.each_index(&keys, |b, index| {
            let at = b.into_temp(RValue::Load(Place::Index { base: key_base, index: Box::new(index) }), Ty::Str, Repr::F64);
            let item = b.dict_get(members.clone(), at.clone(), &Ty::Unknown, Ty::Unknown, Repr::F64);
            let item = b.into_temp(item, Ty::Unknown, Repr::F64);
            let revived = b.user_call(name.to_string(), vec![item, at.clone(), reviver.clone(), held.clone()], Ty::Unknown, Repr::F64);
            let revived = b.into_temp(revived, Ty::Unknown, Repr::F64);
            let gone = b.into_temp(RValue::Binary(BinOp::Eq, revived.clone(), Operand::Const(Const::Undef)), Ty::Bool, Repr::Int);
            let (remove, keep, next) = (b.fresh(), b.fresh(), b.fresh());
            b.terminate(Term::If { cond: gone, then: remove, else_: keep });
            b.start(remove);
            let removed = b.rt_call("ts_map_delete", vec![members.clone(), Operand::Const(Const::F64(0)), at.clone()], Ty::Bool, Repr::Int);
            b.emit(StmtKind::Eval(removed));
            b.terminate(Term::Goto(next));
            b.start(keep);
            b.dict_set(members.clone(), at, revived);
            b.terminate(Term::Goto(next));
            b.start(next);
            Ok(())
        })?;
        self.terminate(Term::Goto(call));

        self.start(call);
        // The holder first, which is where a callee that takes a receiver
        // reads it from; the count is of the arguments and leaves it out.
        let answer = self.closure_call(Callee::Closure(reviver), vec![Operand::Copy(Place::Local(holder)), Operand::Copy(Place::Local(key)), held], 2, Ty::Unknown, Repr::F64);
        let answer = self.into_temp(answer, Ty::Unknown, Repr::F64);
        self.terminate(Term::Return(Some(answer)));
        Ok(())
    }

    /// The document is not the type: the block ends here.
    fn json_mismatch(&mut self, cursor: &Operand) {
        let refuse = self.rt_call("ts_json_read_missing", vec![cursor.clone()], Ty::Void, Repr::Int);
        self.emit(StmtKind::Eval(refuse));
        self.terminate(Term::Unreachable);
    }

    /// The body of one layout's reader: a name at a time, each answered by the
    /// runtime as the index of the field it is, so the dispatch is a jump
    /// table and the value is read by the code for that field's type.
    pub(in crate::build) fn json_read_layout(&mut self, cursor: &Operand, shape: u32) -> R<()> {
        let layout = self.a.shapes[shape as usize].fields.clone();
        let names = self.layout_names(shape);
        // The document's order, for a layout that keeps one: a name the
        // document repeats keeps the place it first had.
        let log = crate::infer::shape_log(self.a, shape).map(|(_, words)| self.log_registers(words));
        let mut slots = Vec::with_capacity(layout.len());
        for field in &layout {
            let slot = self.temp(field.ty.clone(), field.repr);
            self.emit(StmtKind::Assign(Place::Local(slot), RValue::Use(zero_of(&field.ty, field.repr))));
            slots.push(slot);
        }
        let seen = self.temp(Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(seen), RValue::Use(Operand::Const(Const::Int(0)))));
        let index = self.temp(Ty::Num, Repr::Int);
        // A layout that keeps what its type does not declare reads a name it
        // does not have into the object's record, where the other passes
        // over it.
        let open = crate::infer::shape_rest_slot(self.a, shape).is_some();
        let step = if open { "ts_json_read_open" } else { "ts_json_read_key" };
        let first = self.rt_call(step,
            vec![cursor.clone(), names.clone(), Operand::Const(Const::Int(1)), Operand::Const(Const::Int(0))], Ty::Num, Repr::Int);
        self.emit(StmtKind::Assign(Place::Local(index), first));
        let (head, done) = (self.fresh(), self.fresh());
        let arms: Vec<(Const, BlockId)> = (0..layout.len()).map(|i| (Const::Int(i as i64), self.fresh())).collect();
        self.terminate(Term::Goto(head));
        self.start(head);
        self.terminate(Term::Switch { scrutinee: Operand::Copy(Place::Local(index)), arms: arms.clone(), default: done });
        for (at, (field, (_, block))) in layout.iter().zip(&arms).enumerate() {
            self.start(*block);
            let value = self.json_read(cursor, &field.ty, field.repr)?;
            self.emit(StmtKind::Assign(Place::Local(slots[at]), RValue::Use(value)));
            if let Some(log) = &log {
                let had = self.into_temp(RValue::Binary(BinOp::BitAnd, Operand::Copy(Place::Local(seen)),
                    Operand::Const(Const::Int(1i64 << at))), Ty::Num, Repr::Int);
                let fresh = self.into_temp(RValue::Binary(BinOp::Eq, had, Operand::Const(Const::Int(0))), Ty::Bool, Repr::Int);
                let (add, next) = (self.fresh(), self.fresh());
                self.terminate(Term::If { cond: fresh, then: add, else_: next });
                self.start(add);
                self.log_append(log, Operand::Const(Const::Int(at as i64 + 1)));
                self.terminate(Term::Goto(next));
                self.start(next);
            }
            let with = self.into_temp(RValue::Binary(BinOp::BitOr, Operand::Copy(Place::Local(seen)),
                Operand::Const(Const::Int(1i64 << at))), Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(seen), RValue::Use(with)));
            let next = self.rt_call(step,
                vec![cursor.clone(), names.clone(), Operand::Const(Const::Int(0)), Operand::Const(Const::Int(at as i64 + 1))], Ty::Num, Repr::Int);
            self.emit(StmtKind::Assign(Place::Local(index), next));
            self.terminate(Term::Goto(head));
        }
        self.start(done);
        let mut required: i64 = 0;
        let mut present = crate::mir::Presence::default();
        // `seen` is one word of sixty-four and a layout's presence is words of
        // thirty-two, so the fields it decides are split where those are.
        let mut carried: [Vec<(u32, u32)>; 2] = [Vec::new(), Vec::new()];
        for (at, field) in layout.iter().enumerate() {
            if field.may_be_absent() {
                carried[at / 32].push(((at % 32) as u32, at as u32));
            } else {
                required |= 1i64 << at;
                present.set(at);
            }
        }
        let had = self.into_temp(RValue::Binary(BinOp::BitAnd, Operand::Copy(Place::Local(seen)), Operand::Const(Const::Int(required))), Ty::Num, Repr::Int);
        let whole = self.into_temp(RValue::Binary(BinOp::Eq, had, Operand::Const(Const::Int(required))), Ty::Bool, Repr::Int);
        let (build, missing) = (self.fresh(), self.fresh());
        self.terminate(Term::If { cond: whole, then: build, else_: missing });
        self.start(missing);
        self.json_mismatch(cursor);
        self.start(build);
        let mut spread = Vec::new();
        if self.presence_of(&FieldOwner::Shape(shape)).is_some() {
            for (word, pairs) in carried.into_iter().enumerate().filter(|(_, pairs)| !pairs.is_empty()) {
                let shifted = self.into_temp(RValue::Binary(BinOp::Shr, Operand::Copy(Place::Local(seen)),
                    Operand::Const(Const::Int(32 * word as i64))), Ty::Num, Repr::Int);
                let half = self.into_temp(RValue::Binary(BinOp::BitAnd, shifted,
                    Operand::Const(Const::Int(0xFFFF_FFFF))), Ty::Num, Repr::Int);
                spread.push((half, pairs));
            }
        }
        if let Some(log) = &log {
            present.log = Some(vec![self.gathered_log(shape, log, &mut spread)]);
        }
        let rest = open.then(|| {
            let taken = self.rt_call("ts_json_read_rest", vec![cursor.clone()], crate::infer::rest_ty(), Repr::F64);
            self.into_temp(taken, crate::infer::rest_ty(), Repr::F64)
        });
        let fields = slots.iter().map(|slot| Operand::Copy(Place::Local(*slot))).collect();
        let object = RValue::Object { shape, fields, present, spread, on_stack: false };
        let built = self.into_temp(object, self.a.shape_ty(shape), Repr::F64);
        if let Some(rest) = rest {
            self.set_rest(&built, shape, rest);
        }
        self.terminate(Term::Return(Some(built)));
        Ok(())
    }
}
