//! `TypeMapper`: what an instantiation replaces. Mappers are interned in the
//! checker by index, so a type instantiated under one can name it.

use crate::types::TypeId;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct MapperId(pub u32);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Mapper {
    /// Each source to the target at its index (`newArrayTypeMapper`, and the
    /// simple one-pair form).
    Array { sources: Vec<TypeId>, targets: Vec<TypeId> },
    /// The first, then the second over what it answered.
    Composite(MapperId, MapperId),
    /// The second over what the first answered, with no instantiation
    /// between (`MergedTypeMapper`).
    Merged(MapperId, MapperId),
    /// Every type parameter to the wildcard type.
    Permissive,
    /// Every type parameter to a copy of it with no constraint.
    Restrictive,
    /// Every type to itself, noting a variance marker reached
    /// (`reportUnreliableMapper` and `reportUnmeasurableMapper`).
    ReportUnreliable,
    ReportUnmeasurable,
    /// An inference context's type parameters to what they have inferred,
    /// fixing each as it is read (`InferenceContext.mapper`) or not
    /// (`nonFixingMapper`).
    Fixing(crate::inference::InferenceContextId),
    NonFixing(crate::inference::InferenceContextId),
    /// Each type parameter whose name is listed to the type beside it: a
    /// host's own instantiation, whose scopes bind parameters by name.
    Names(Vec<(String, TypeId)>),
    /// Every type parameter to its constraint, or `unknown` where it has
    /// none: a generic read at the widest it admits.
    Constraints,
}
