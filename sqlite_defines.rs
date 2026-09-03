// SQLite's defines, in the one place they are written, and included rather
// than imported: a build script cannot read a `const` out of the crate it
// builds, and two of the five readers here are build scripts.
//
// What decides them is node's own build rather than anything here: `PRAGMA
// compile_options` through its `node:sqlite` is where every one was read off,
// so a program that runs under both engines meets the same feature set and the
// same limits. The two halves and what each measured are in
// `runtime/vendor/NOTICE`; the short version is that the feature half is
// node's, the speed half node does not have measured as noise, and
// `THREADSAFE` is the only one on the list that moves a number.
//
// `SQLITE_ENABLE_UPDATE_DELETE_LIMIT` is the one node lacks, and it is why the
// amalgamation is generated rather than downloaded: the define is read while
// the parser is generated and does nothing afterwards.
//
// Five readers, and that is why this is a file rather than a constant. The
// amalgamation a program links; `runtime/sqlite.c`, which includes a header
// half of these change; `sqlcheck/build.rs`, which is the same amalgamation
// compiled into the compiler so a statement can be prepared while compiling;
// `runtime/tests/run.sh` and `benchmarks/sqlite/run.sh`, which read the list
// out of here with grep because a second copy is what stopped every one of
// those tests linking.
[
    // Node's feature half, in the order `compile_options` prints it.
    // `SESSION` is built on `PREUPDATE_HOOK` and fails at the first
    // `createSession` without it, so the two travel together.
    "-DSQLITE_ENABLE_COLUMN_METADATA=1",
    "-DSQLITE_ENABLE_DBSTAT_VTAB=1",
    "-DSQLITE_ENABLE_FTS3=1",
    "-DSQLITE_ENABLE_FTS3_PARENTHESIS=1",
    "-DSQLITE_ENABLE_FTS5=1",
    "-DSQLITE_ENABLE_GEOPOLY=1",
    "-DSQLITE_ENABLE_MATH_FUNCTIONS=1",
    "-DSQLITE_ENABLE_PERCENTILE=1",
    "-DSQLITE_ENABLE_PREUPDATE_HOOK=1",
    "-DSQLITE_ENABLE_RBU=1",
    "-DSQLITE_ENABLE_RTREE=1",
    "-DSQLITE_ENABLE_SESSION=1",
    "-DSQLITE_ENABLE_UPDATE_DELETE_LIMIT=1",
    // Node has this one too, and it is the only member of the speed half that
    // survived being measured against node's own build rather than bun's.
    "-DSQLITE_DEFAULT_MEMSTATUS=0",
    // Multi-thread rather than node's serialized. A connection is one thread's
    // here by construction, so the per-call mutex node pays for guards
    // nothing, and taking it out is worth 47 ns a row to 27 on a hundred
    // thousand of them. Not `0`, which would leave sqlite's own globals
    // unguarded the moment a helper runs on the pool.
    "-DSQLITE_THREADSAFE=2",
]
