# Oxc resolver dependency patch

Source: the published `oxc_resolver` 11.24.3 crate, with its original
`Cargo.toml`, `Cargo.toml.orig`, README and `.cargo_vcs_info.json` retained.
The MIT license is copied from the upstream repository at
`c442f17b` (the 11.24.3 source checkout).

The local change distinguishes a resolved path, explicit `null`, and an
unmatched condition during recursive package-target resolution. An explicit
null blocks later conditions; an unmatched condition permits them. Arrays
retain the last null or invalid-target error without confusing unmatched
conditions with null. Invalid scalar targets remain errors in both JSON
backends. The behavior follows Node's `resolvePackageTarget` in
`lib/internal/modules/esm/resolve.js`.

Array entries propagate errors other than invalid package targets, including
missing bare imports. This follows Node rather than Oxc's enhanced-resolve
compatibility fallback, which could silently select a different implementation.

Only `src/lib.rs`, `src/package_json/mod.rs`, `src/package_json/serde.rs`
and `src/package_json/simd.rs` differ from the published sources. The Cargo
workspace patch applies this fix to all consumers, including the compiler and
the API ledger. There is no second resolver in either consumer.

`crates/ferrits/tests/resolver_targets.rs` compares package imports and exports
with Node using static fixtures. The ledger's conditional-null regression also
exercises this dependency through the compiler's resolver configuration.
