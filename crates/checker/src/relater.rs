//! `relater.go`: whether one type is related to another under a relation.
//! The simple cases here are `isSimpleTypeRelatedTo`; the structural walk
//! over object types is `structuredTypeRelatedTo`, ported to the depth the
//! checker uses it so far.

use crate::checker::Checker;
use crate::types::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Relation {
    Identity,
    Subtype,
    StrictSubtype,
    Assignable,
    Comparable,
}

impl Checker<'_> {
    pub fn is_type_assignable_to(&mut self, source: TypeId, target: TypeId) -> bool {
        self.is_type_related_to(source, target, Relation::Assignable)
    }

    pub fn is_type_strict_subtype_of(&mut self, source: TypeId, target: TypeId) -> bool {
        self.is_type_related_to(source, target, Relation::StrictSubtype)
    }

    pub fn is_type_related_to(&mut self, source: TypeId, target: TypeId, relation: Relation) -> bool {
        if source == target {
            return true;
        }
        let s = self.get_regular_type(source);
        let t = self.get_regular_type(target);
        if s == t {
            return true;
        }
        if relation == Relation::Identity {
            return false;
        }
        if self.is_simple_type_related_to(s, t, relation) {
            return true;
        }
        let (sf, tf) = (self.flags(s), self.flags(t));
        if sf.intersects(TypeFlags::UNION) {
            let members = self.ty(s).types().to_vec();
            return members.iter().all(|m| self.is_type_related_to(*m, t, relation));
        }
        if tf.intersects(TypeFlags::UNION) {
            let members = self.ty(t).types().to_vec();
            return members.iter().any(|m| self.is_type_related_to(s, *m, relation));
        }
        if tf.intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(t).types().to_vec();
            return members.iter().all(|m| self.is_type_related_to(s, *m, relation));
        }
        if sf.intersects(TypeFlags::INTERSECTION) {
            let members = self.ty(s).types().to_vec();
            return members.iter().any(|m| self.is_type_related_to(*m, t, relation));
        }
        if sf.intersects(TypeFlags::OBJECT) && tf.intersects(TypeFlags::OBJECT) {
            return self.structured_type_related_to(s, t, relation);
        }
        false
    }

    /// `isSimpleTypeRelatedTo`.
    fn is_simple_type_related_to(&mut self, s: TypeId, t: TypeId, relation: Relation) -> bool {
        let (sf, tf) = (self.flags(s), self.flags(t));
        if tf.intersects(TypeFlags::ANY) || sf.intersects(TypeFlags::NEVER) {
            return true;
        }
        if tf.intersects(TypeFlags::UNKNOWN) && !(relation == Relation::StrictSubtype && sf.intersects(TypeFlags::ANY)) {
            return true;
        }
        if tf.intersects(TypeFlags::NEVER) {
            return false;
        }
        if sf.intersects(TypeFlags::STRING_LIKE) && tf.intersects(TypeFlags::STRING) {
            return true;
        }
        if sf.intersects(TypeFlags::NUMBER_LIKE) && tf.intersects(TypeFlags::NUMBER) {
            return true;
        }
        if sf.intersects(TypeFlags::BIG_INT_LIKE) && tf.intersects(TypeFlags::BIG_INT) {
            return true;
        }
        if sf.intersects(TypeFlags::BOOLEAN_LIKE) && tf.intersects(TypeFlags::BOOLEAN) {
            return true;
        }
        if sf.intersects(TypeFlags::ES_SYMBOL_LIKE) && tf.intersects(TypeFlags::ES_SYMBOL) {
            return true;
        }
        if sf.intersects(TypeFlags::UNDEFINED) && tf.intersects(TypeFlags::VOID) {
            return true;
        }
        if (relation == Relation::Assignable || relation == Relation::Comparable) && sf.intersects(TypeFlags::ANY) {
            return true;
        }
        if sf.intersects(TypeFlags::OBJECT | TypeFlags::NON_PRIMITIVE) && tf.intersects(TypeFlags::NON_PRIMITIVE) {
            return true;
        }
        false
    }

    /// Every property of the target is a property of the source whose type is
    /// related, and every signature of the target has one in the source.
    fn structured_type_related_to(&mut self, s: TypeId, t: TypeId, relation: Relation) -> bool {
        if let (TypeData::Object(ObjectKind::Reference { target: st, args: sa }), TypeData::Object(ObjectKind::Reference { target: tt, args: ta })) =
            (self.ty(s).data.clone(), self.ty(t).data.clone())
            && st == tt
            && sa.len() == ta.len()
        {
            // Covariant over the arguments until variances are measured.
            return sa.iter().zip(&ta).all(|(a, b)| self.is_type_related_to(*a, *b, relation));
        }
        let target_props = self.get_properties_of_type(t);
        for p in target_props {
            let name = self.symbols.get(p).name.clone();
            let optional = self.symbols.get(p).flags.intersects(crate::symbol::SymbolFlags::OPTIONAL);
            match self.get_property_of_type(s, &name) {
                Some(sp) => {
                    let st = self.get_type_of_symbol(sp);
                    let tt = self.get_type_of_symbol(p);
                    if !self.is_type_related_to(st, tt, relation) {
                        return false;
                    }
                }
                None if optional => {}
                None => return false,
            }
        }
        let tr = self.resolve_structured_type_members(t);
        let sr = self.resolve_structured_type_members(s);
        if !tr.call_signatures.is_empty() && sr.call_signatures.is_empty() {
            return false;
        }
        if !tr.construct_signatures.is_empty() && sr.construct_signatures.is_empty() {
            return false;
        }
        true
    }
}
