//! A member's rule answered from the types of its arguments alone.
//!
//! A rule is written against a call: the arguments typed, and whatever the
//! call wrote out. Two readers have the types and no call. A member held as a
//! value is a function, and what it answers is the rule over its own
//! parameters; a module standing where an interface is wanted answers each
//! method the interface declares with the function of that name, called with
//! the method's parameters. Both ask here.
//!
//! The second is asked while checking and only then. A string literal type
//! is erased once checking is over, so the builder asking again would be
//! asking about `string` where the interface wrote `"utf8"`; what the
//! relation was told is kept in `Analysis::module_methods` and the builder
//! reads that. A value's own parameters name no literal, so `value` answers
//! the same at either time.
//!
//! Nothing is interned: the analysis is read and never written. A rule that
//! would have made a layout or a union has an answer only a call can give,
//! and says so.

use std::sync::Arc;
use super::*;
use crate::infer::{Analysis, Field};

struct Typed<'a> {
    a: &'a Analysis,
    member: &'static str,
    args: &'a [Ty],
    recv: Ty,
    made: bool,
}

impl Ret for Typed<'_> {
    fn member(&self) -> &str { self.member }
    fn args(&self) -> &[Ty] { self.args }
    fn type_args(&self) -> &[Ty] { &[] }
    fn written_name(&self, _: usize) -> Option<String> { None }
    fn written_opt(&self, _: usize, _: &str) -> Option<String> { None }
    fn fields_of(&self, shape: u32) -> Vec<Field> { self.a.shapes[shape as usize].fields.clone() }
    fn tagged_members(&self, t: &Ty) -> Option<Vec<Ty>> { self.a.tagged_members(t) }
    fn buffer_source(&self, t: &Ty) -> bool { self.a.buffer_source(t) }
    fn show(&self, t: &Ty) -> String { self.a.show(t).to_string() }
    fn keys_of(&self, shape: u32) -> Vec<String> { self.a.shapes[shape as usize].keys.clone() }
    fn has_class(&self, name: &str) -> bool { self.a.classes.contains_key(name) }
    fn intern_record(&mut self, name: &str, fields: Vec<Field>) -> u32 {
        if let Some(&id) = self.a.record_shapes.get(&format!("@rec {name}")) {
            return id;
        }
        if let Some(Ty::Shape(id)) = record::interned(&self.a.shapes, name) {
            return id;
        }
        self.intern_shape(fields)
    }
    fn intern_shape(&mut self, mut fields: Vec<Field>) -> u32 {
        fields.sort_by(|a, b| a.name.cmp(&b.name));
        let matches = |sh: &crate::infer::Shape| {
            !sh.iface
                && !sh.null_proto
                && sh.brands.is_empty()
                && sh.index_value.is_none()
                && sh.fields.len() == fields.len()
                && sh.fields.iter().zip(&fields).all(|(a, b)| {
                    a.name == b.name && a.ty == b.ty && a.optional == b.optional
                })
        };
        if let Some(id) = self
            .a
            .shapes
            .iter()
            .position(|sh| sh.name.is_none() && matches(sh))
            .or_else(|| self.a.shapes.iter().position(matches))
        {
            return id as u32;
        }
        self.made = true;
        0
    }
    fn intern_row(&mut self, _: Vec<Field>) -> u32 {
        self.made = true;
        0
    }
    fn intern_sum(&mut self, mut members: Vec<Ty>) -> Ty {
        let has_bool = members.contains(&Ty::Bool)
            || (members.contains(&Ty::BoolLit(true)) && members.contains(&Ty::BoolLit(false)));
        if has_bool {
            members.retain(|m| !matches!(m, Ty::BoolLit(_)));
            if !members.contains(&Ty::Bool) {
                members.push(Ty::Bool);
            }
        }
        members.sort();
        members.dedup();
        if let Some(id) = self.a.sums.iter().position(|s| s.members == members) {
            return Ty::Sum(id as u32);
        }
        if !self.a.viewed.is_empty() {
            let mut viewed: Vec<Ty> = members.iter().map(|m| self.a.viewed_ty(m)).collect();
            viewed.sort();
            viewed.dedup();
            if let Some(id) = self.a.sums.iter().position(|s| s.members == viewed) {
                return Ty::Sum(id as u32);
            }
        }
        self.made = true;
        Ty::Void
    }
    fn settled_union(&mut self, value: Ty) -> Ty {
        self.made = true;
        value
    }
    fn recv(&self) -> &Ty { &self.recv }
    fn sql_row(&mut self) -> Option<Ty> { None }
    fn pg_row(&mut self) -> Option<Ty> { None }
    fn intl_resolved(&mut self) -> Result<Ty, String> {
        Err("`resolvedOptions` answers the options a construction wrote".into())
    }
    fn proves(&self, _: usize) -> Option<Ty> { None }
}

/// What the member answers when called with arguments of these types.
pub fn answer(a: &Analysis, member: &'static Member, args: &[Ty]) -> Result<Ty, String> {
    let Some(rule) = member.ret_from else {
        return record::resolve_interned(&a.shapes, &(member.ret)(&Ty::Void))
            .map(|ty| a.viewed_ty(&ty))
            .ok_or_else(|| format!("`{}` answers a record no call has made yet", member.name));
    };
    let mut typed = Typed { a, member: member.name, args, recv: Ty::Void, made: false };
    let answer = rule(&mut typed)?;
    if typed.made {
        return Err(format!(
            "what `{}` answers is decided where it is called with its arguments written",
            member.name
        ));
    }
    Ok(answer)
}

/// What the member answers called as a method of this signature, or why it
/// cannot be: every parameter the signature has is one the member takes, and
/// the answer is the rule's over those.
///
/// A parameter the table writes `_` or `Opts` for is the rule's and the
/// lowering's to hold to account, as it is at a call.
pub fn called_as(a: &Analysis, member: &'static Member, target: &crate::ty::FnTy) -> Result<Ty, String> {
    let what = format!("{}.{}", member.surface, member.name);
    if let Some(why) = member.lower.unbuilt(member.surface, member.name) {
        return Err(why);
    }
    if !member.has_value() {
        return Err(format!(
            "`{what}` is lowered from the call that writes it, and a module behind an interface has \
             no such call to give it"
        ));
    }
    let declared = (member.params)(&Ty::Void);
    if member.is_variadic {
        if !target.rest && target.params.len() < member.min {
            return Err(format!("`{what}` takes at least {} arguments", member.min));
        }
    } else if target.rest || target.params.len() < member.min || target.params.len() > declared.len() {
        return Err(format!("`{what}` takes {} to {} arguments", member.min, declared.len()));
    }
    for (i, (given, want)) in target.params.iter().zip(&declared).enumerate() {
        if matches!(want, Ty::Void | Ty::Unknown) {
            continue;
        }
        let want = record::resolve_interned(&a.shapes, want).unwrap_or_else(|| want.clone());
        let held = if member.defaults_at(i) { given.inner() } else { given };
        if !held.assignable_to(&want) {
            return Err(format!(
                "`{what}` takes a `{}` at position {i}, and this is a `{}`",
                a.show(&want),
                a.show(given)
            ));
        }
    }
    answer(a, member, &target.params)
}

/// The member held as a value: a function over the parameters the table
/// gives it, answering what its rule says of those.
pub fn value(a: &Analysis, member: &'static Member) -> Option<crate::ty::FnTy> {
    let declared = record::resolve_interned(&a.shapes, &member.value_type()?)?;
    let Ty::Fn(mut signature) = a.viewed_ty(&declared) else { return None };
    if matches!(member.lower, Lower::Args(_)) {
        Arc::make_mut(&mut signature).ret = answer(a, member, &signature.params).ok()?;
    }
    Some(Arc::unwrap_or_clone(signature))
}
