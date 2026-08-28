//! `Reflect`, none of which exists. It is the dynamic tier's surface: every
//! member reaches a property by a name computed at run time, which is what
//! `NEXT-ES2026.md` stage 5 is about.

use super::*;

members! {
    "Reflect" {
        fn get(Str, Str) -> Str = Lower::Todo;
        fn set(Str, Str, Str) -> Bool = Lower::Todo;
        fn has(Str, Str) -> Bool = Lower::Todo;
        fn ownKeys(Str) -> [Str] = Lower::Todo;
        fn deleteProperty(Str, Str) -> Bool = Lower::Todo;
        fn getPrototypeOf(Str) -> Str = Lower::Todo;
    }
}
