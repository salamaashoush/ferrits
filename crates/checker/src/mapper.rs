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
    /// The first, and the second where the first left a type unchanged.
    Merged(MapperId, MapperId),
}
