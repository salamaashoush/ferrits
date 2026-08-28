//! The `process` global, which is not an import.

use super::*;

members! {
    "process" {
        opt0 exit(Num) -> Never = Lower::Rt("ts_exit", &[AtOr(0, Lit::F64(0.0))]);
        fn cwd() -> Str = Lower::Rt("ts_cwd", &[]);
        prop argv() -> [Str] = Lower::Value("ts_argv");
        prop env() -> (Map<Str, Str>) = Lower::Value("ts_env");
        prop platform() -> Str = Lower::Value("ts_platform");
    }
}
