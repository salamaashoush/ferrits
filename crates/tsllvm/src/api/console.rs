//! `console`.
//!
//! `log` and its aliases take any number of arguments of any printable type,
//! which is what `rest` says. Their typing stays custom because what console
//! refuses is part of it: a class instance has no printed form here yet, and
//! saying so at the call is better than printing something node would not.
//!
//! The rest divides cleanly. A member whose whole job is a counter or a label
//! table is a line of table; one that prints its arguments is `Custom`,
//! because printing them is the walk `build.rs` emits from their types.

use super::*;

members! {
    "console" {
        rest log() -> Void = Lower::Custom(crate::build::lower::console::member);
        rest error() -> Void = Lower::Custom(crate::build::lower::console::member);
        rest warn() -> Void = Lower::Custom(crate::build::lower::console::member);
        rest info() -> Void = Lower::Custom(crate::build::lower::console::member);
        // node's `debug` is `log` under another name, and its `dir` prints one
        // value with no format-string handling.
        rest debug() -> Void = Lower::Custom(crate::build::lower::console::member);
        rest dir() -> Void = Lower::Custom(crate::build::lower::console::member);

        // `group` prints its arguments and then indents everything after it.
        // `groupCollapsed` is the same function in node: there is nothing to
        // collapse outside a browser's devtools.
        rest group() -> Void = Lower::Custom(crate::build::lower::console::member);
        rest groupCollapsed() -> Void = Lower::Custom(crate::build::lower::console::member);
        fn groupEnd() -> Void = Lower::Rt("ts_console_group_end", &[]);

        // A false assertion goes to stderr with the prefix node gives it.
        rest assert() -> Void = Lower::Custom(crate::build::lower::console::member);

        // The label defaults to `default`, which is the string node uses and
        // prints, not an absence.
        opt0 count(Str) -> Void =
            Lower::Rt("ts_console_count", &[AtOr(0, S("default"))]);
        opt0 countReset(Str) -> Void =
            Lower::Rt("ts_console_count_reset", &[AtOr(0, S("default"))]);
        opt0 time(Str) -> Void =
            Lower::Rt("ts_console_time", &[AtOr(0, S("default"))]);
        opt0 timeEnd(Str) -> Void =
            Lower::Rt("ts_console_time_end", &[AtOr(0, S("default"))]);
        opt0 timeLog(Str) -> Void =
            Lower::Rt("ts_console_time_log", &[AtOr(0, S("default"))]);

        // Only a terminal can be cleared; to a pipe this writes nothing, which
        // is node's own check and not a simplification.
        fn clear() -> Void = Lower::Rt("ts_console_clear", &[]);

        // Declared and not built, each for a reason that is not effort.
        //
        // `trace` prints the stack above it, and this compiler emits no frame
        // information a walker could read: an approximation of a stack trace is
        // worse than none, and the contract's answer to that is to stop.
        rest trace() -> Void = Lower::Todo;
        // The columns come from the type of the rows, so the header is a
        // constant here where node derives it by walking every row.
        rest table() -> Void = Lower::Custom(crate::build::lower::console::member);
        // `log` under a fifth name. The inspector protocol is what this means
        // in a browser and node has none to attach to, so node forwards it and
        // writes what `console.log` writes; this line used to say it was
        // browser-only, which one `node -e` disproves.
        rest dirxml() -> Void = Lower::Custom(crate::build::lower::console::member);
    }

    // The class. Every method is the global's, run against this object's pair
    // of streams and its own group depth: `build.rs` brackets the call with
    // `ts_console_bind`, so there is one implementation and not two.
    "Console.prototype" {
        rest log() -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        rest error() -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        rest warn() -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        rest info() -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        rest debug() -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        rest dir() -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        rest table() -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        rest group() -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        rest groupCollapsed() -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        fn groupEnd() -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        rest assert() -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        opt0 count(Str) -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        opt0 countReset(Str) -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        opt0 time(Str) -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        opt0 timeEnd(Str) -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        opt0 timeLog(Str) -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        fn clear() -> Void = Lower::Custom(crate::build::lower::console::bound_member);
        rest trace() -> Void = Lower::Todo;
        rest dirxml() -> Void =
            Lower::Custom(crate::build::lower::console::bound_member);
    }
}
