//! `Promise`, both halves.
//!
//! The statics answer a promise whose type comes from what they were handed,
//! which is why every one of them is `Custom`: the table cannot say "a promise
//! of the element type of the array in argument zero".

use super::*;

members! {
    "Promise" {
        fn all(Str) -> Str = Lower::Custom(crate::build::lower::promise::statik);
        fn race(Str) -> Str = Lower::Custom(crate::build::lower::promise::statik);
        fn any(Str) -> Str = Lower::Custom(crate::build::lower::promise::statik);
        fn allSettled(Str) -> Str = Lower::Custom(crate::build::lower::promise::statik);
        fn resolve(Str) -> Str = Lower::Custom(crate::build::lower::promise::statik);
        fn reject(Str) -> Str = Lower::Custom(crate::build::lower::promise::statik);
        fn withResolvers() -> Str = Lower::Custom(crate::build::lower::promise::statik);
        // ES2025, and the one addition that is a wrapper rather than a new
        // shape: it runs its callback now and catches a synchronous throw.
        fn try(Str) -> Str = Lower::Todo;
    }

    "Promise.prototype" {
        fn then(Str) -> Str = Lower::Custom(crate::build::lower::promise::reaction);
        fn catch(Str) -> Str = Lower::Custom(crate::build::lower::promise::reaction);
        fn finally(Str) -> Str = Lower::Custom(crate::build::lower::promise::reaction);
    }
}
