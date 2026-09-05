//! `tsllvm regex-ir`: the matcher for one pattern.
//!
//! The generator is below the mid-level representation and answers in LLVM
//! IR, so this is how it is exercised without a program around it.

use crate::{fail, regex};

pub fn run(pattern: &str, flags: &str) {
    match regex::parse(pattern, flags) {
        Ok(re) => print!("{}", regex::emit::matcher(&re, "ts.re.test")),
        Err(e) => fail(&e),
    }
}
