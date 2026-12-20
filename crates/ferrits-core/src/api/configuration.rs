use super::*;
use crate::compilation::Field;

members! {
    "ferrits:build" {
        fn feature(Str) -> Bool = Lower::Query(crate::compilation::Query::Feature);
        prop debug() -> Bool = Lower::Config(Field::Debug);
    }
    "ferrits:build.target" {
        fn hasFeature(Str) -> Bool = Lower::Query(crate::compilation::Query::Cpu);
        prop arch() -> Str = Lower::Config(Field::Arch);
        prop os() -> Str = Lower::Config(Field::Os);
        prop environment() -> Str = Lower::Config(Field::Environment);
        prop abi() -> Str = Lower::Config(Field::Abi);
        prop vendor() -> Str = Lower::Config(Field::Vendor);
        prop pointerWidth() -> Num = Lower::Config(Field::PointerWidth);
        prop endian() -> Str = Lower::Config(Field::Endian);
        prop threads() -> Bool = Lower::Config(Field::Threads);
    }
}
