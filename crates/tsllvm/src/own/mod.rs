//! Ownership and storage, decided while compiling: which values are counted,
//! which are borrowed, where each allocation lives and who lets go of it.
//! `docs/plans/memory.md` is the design.

pub mod table;
