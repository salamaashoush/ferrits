//! The `process` global, which is not an import.

use super::*;

members! {
    "process" {
        opt0 exit(Num) -> Never = Lower::Rt("ts_exit", &[AtOr(0, Lit::F64(0.0))]);
        fn cwd() -> Str = Lower::Rt("ts_cwd", &[]);
        prop argv() -> [Str] = Lower::Value("ts_argv");
        // node types this `Record<string, string | undefined>`, and it is an
        // object: `Object.keys(process.env)` answers its names and a missing
        // one reads back `undefined`. A `Map` answered neither.
        prop env() -> (Record<Str>) = Lower::Value("ts_env");
        prop platform() -> Str = Lower::Value("ts_platform");

        // The standard descriptors, as the stream objects node exposes rather
        // than as three helpers writing to a fixed number. `console.log`
        // writes through the same object and the same buffer, which is what
        // keeps a program that mixes the two in the order it wrote them.
        prop stdout() -> Stdio = Lower::Rt("ts_stdio", &[Const(F(1.0))]);
        prop stderr() -> Stdio = Lower::Rt("ts_stdio", &[Const(F(2.0))]);
        prop stdin() -> Stdio = Lower::Rt("ts_stdio", &[Const(F(0.0))]);
    }
}
