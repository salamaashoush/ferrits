//! `ferrits:threads`: immutable object graphs shared between threads by
//! reference.
//!
//! `publish(v)` marks `v` and everything it reaches immortal and immutable,
//! and a published graph crosses a port as the pointer it is rather than as a
//! copy. `@scriptc/threads` resolves here, so a program written against that
//! package gets the same contract compiled. `docs/design/threads.md` has the
//! design.

use super::*;

/// What `publish` answers: the value it was handed, at the type it was
/// handed at. The type is recorded, which is what the walk is written from
/// and what decides the stores that carry the guard.
fn published_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(t) = r.args().first().cloned() else {
        return Err("`publish` needs the value to publish".into());
    };
    r.published(&t)?;
    Ok(t)
}

members! {
    "ferrits:threads" {
        fn publish(_) -> _ from published_ty = Lower::Custom(crate::build::lower::threads::publish);
        // Whether a published graph crosses a port by reference, which is the
        // whole point here; under node the same package answers `false`.
        prop sharesPublishedGraphs() -> Bool = Lower::Const(B(true));
    }
}
