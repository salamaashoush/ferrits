//! `node:wasi`: the host a compiled module's WASI imports resolve against.
//!
//! Node's `WASI` builds an import object and hands it to `instantiate`,
//! because node sees the module for the first time when the program runs.
//! Here the imports are bound where the module is compiled, so what the object
//! is for is the state a module runs with: the arguments, the environment and
//! the preopened directories, which are the sandbox.
//!
//! `start` takes the module, exactly as node's does, and calls its `_start`.

use super::*;

members! {
    "WASI.prototype" {
        // The argument is a wasm module namespace, which is not a value here
        // and so is not a type either: the checker takes this member before
        // the arity check and the lowering reads the specifier itself.
        fn start() -> Void = Lower::Custom(crate::build::lower::wasm::start);
        // The same, for a module that exports `_initialize` rather than
        // `_start`: a reactor rather than a command.
        fn initialize() -> Void = Lower::Custom(crate::build::lower::wasm::start);
        // A component exporting `wasi:http/handler`, handed one of the
        // program's requests and answering a promise of its response. Node
        // has no such member, its `WASI` instantiating no component; the
        // module argument is taken the way `start`'s is.
        fn handle() -> (Promise<Response>) = Lower::Custom(crate::build::lower::wasm::handle);
        // Node builds one to hand to `instantiate`. There is nothing to hand
        // it to here, the imports being bound where the module is compiled.
        fn getImportObject() -> Void = Lower::Todo;
        opt1 finalizeBindings(_, Opts) -> Void = Lower::Todo;
    }
}
