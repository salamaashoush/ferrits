//! `node:assert`: the failure, and the comparison the compiler cannot emit.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // Every one of these leaves by throwing, so none may be `NOUNWIND` and
    // none may be `NORETURN` either: `unwinds()` reads the second as a helper
    // that ends the process, the way `ts_oob` does, and a body calling one
    // keeps `nounwind` and loses its landing pad. A `try` around an assertion
    // has to be able to take it, which is the whole of how the test runner
    // reports a failing test. `ts_null_assert` is the one to copy.
    rt("ts_assert_fail", "void", &["ptr", "ptr"], Flag::COLD),
    rt("ts_assert_fail_cmp", "void", &["i32", "i32", "ptr", "ptr", "ptr"], Flag::COLD),
    rt("ts_assert_if_error", "void", &["ptr"], Flag::COLD),
    rt("ts_assert_fail_match", "void", &["i32", "ptr", "ptr", "ptr"], Flag::COLD),
    rt("ts_assert_throws", "void", &["i32", "ptr", "ptr"], Flag::COLD),
    // The two forms of what is being handled that node's messages are made
    // of. Both borrow, so the handler that called them still owes
    // `ts_discard_exc` the reference `ts_throw` handed over.
    rt("ts_assert_exc_message", "ptr", &[], Flag::NOUNWIND),
    rt("ts_assert_exc_text", "ptr", &[], Flag::NOUNWIND),
    rt("ts_assert_error_text", "ptr", &["ptr"], Flag::NOUNWIND),
    // `/source/flags` for a pattern the call did not write down, which is how
    // one appears in the message.
    rt("ts_assert_bytes_eq", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    // The one comparison written here rather than emitted: two of an
    // `unknown`'s six shapes are made of `unknown`, so the switch the builder
    // would write has no end. It can raise, a document deeper than the stack
    // being a `RangeError` rather than a crash.
    rt("ts_assert_deep_unknown", "i32", &["ptr", "ptr", "i32"], f(Flag::COLD, Flag::UNKNOWN)),
    // The same over what two layouts' values hold past their declared
    // properties, each an `unknown` in the record the value keeps.
    rt("ts_assert_deep_rest", "i32", &["ptr", "ptr", "ptr", "ptr", "i32"], f(Flag::COLD, Flag::UNKNOWN)),
];
