//! `node:sqlite`, over the amalgamation in `runtime/vendor/sqlite/`.
//!
//! Nothing here takes or answers a row. A row is built where the column list
//! is known, which is at the call, so what the runtime is asked for is one
//! cell at a time and the loop that would have walked them does not exist.
//! `src/api/sqlite.rs` is the surface these are behind.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The connection. `ts_sqlite_open` takes its options as flags rather than
    // an object, the lowering having read the literal: an option node does not
    // have is a compile error naming it rather than a key nobody looked at.
    rt("ts_sqlite_open", "ptr", &["ptr", "i32", "i32", "i32", "i32", "i32"], Flag::NONE),
    rt("ts_sqlite_db_open", "void", &["ptr"], Flag::NONE),
    rt("ts_sqlite_db_close", "void", &["ptr"], Flag::NONE),
    rt("ts_sqlite_db_location", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_sqlite_exec", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_sqlite_in_transaction", "i32", &["ptr"], Flag::NONE),
    rt("ts_sqlite_enable_load_extension", "void", &["ptr", "i32"], Flag::NONE),
    rt("ts_sqlite_load_extension", "void", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_sqlite_enable_defensive", "void", &["ptr", "i32"], Flag::NONE),
    rt("ts_sqlite_serialize", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_sqlite_deserialize", "void", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_sqlite_prepare", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_sqlite_db_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_sqlite_db_drop", "void", &["ptr"], Flag::NOUNWIND),

    // What the compiler predicted the result columns are, held against what
    // sqlite says once per `prepare`. Every read after it is positional, so a
    // prediction that was wrong would put one column's value under another
    // column's name; this is what makes that stop the program instead.
    rt("ts_sqlite_pin_columns", "void", &["ptr", "ptr"], Flag::NONE),

    // The one member on this boundary the runtime builds rather than the
    // emitter, and the reason is that it is not on a row's path: metadata,
    // read once, where a loop in C is smaller than five emitted calls a
    // column. `Arg::Ops` is how the layout crosses.
    rt("ts_sqlite_columns", "ptr", &["ptr", "ptr"], Flag::NONE),
    // The other row, for a statement whose column list could not be read: a
    // hash table carrying the bit that says it has no prototype, which is a
    // property of the table rather than of the type.
    rt("ts_sqlite_row_new", "ptr", &["ptr"], Flag::NOUNWIND),
    // The cell encoding, handed over once by a program that registers a
    // callback. Nothing else needs it: everywhere else the cells are emitted
    // at the call, where the compiler has the tags in hand.
    rt("ts_sqlite_set_cell_layout", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    // A TypeScript closure sqlite will call. `Flag::SQLCELL` is what makes the
    // module hand the encoding over before anything runs.
    // The one callback with a signature that does not vary, so it needs
    // neither the cell encoding nor an arity.
    rt("ts_sqlite_authorizer", "void", &["ptr", "ptr"], Flag::NONE),
    // The session extension, which `SQLITE_ENABLE_SESSION` and
    // `SQLITE_ENABLE_PREUPDATE_HOOK` are both compiled in for.
    // The one member that leaves the calling thread. A page at a time on the
    // pool, because a whole-database copy on the loop would hold every socket
    // for as long as it took; `SQLITE_THREADSAFE=2` is what allows it, the
    // connection being touched from one thread at a time either way.
    rt("ts_sqlite_backup", "ptr", &["ptr", "ptr", "ptr", "ptr", "double"],
       f(Flag::NONE, Flag::LOOP)),
    rt("ts_sqlite_create_session", "ptr", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_sqlite_session_changeset", "ptr", &["ptr"], Flag::NONE),
    rt("ts_sqlite_session_patchset", "ptr", &["ptr"], Flag::NONE),
    rt("ts_sqlite_session_close", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_sqlite_session_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_sqlite_session_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_sqlite_apply_changeset", "i32", &["ptr", "ptr", "double"], Flag::NONE),
    // The aggregate, whose accumulator is the program's own type: it crosses
    // as a double where it is a number and as a pointer otherwise, which is
    // what `acc_num` says and what the two switches beside `sqlfn_call` are
    // for.
    rt("ts_sqlite_aggregate", "void",
       &["ptr", "ptr", "double", "i32", "i32", "ptr", "ptr", "double", "ptr", "ptr",
         "ptr"],
       f(Flag::NONE, Flag::SQLCELL)),
    rt("ts_sqlite_function", "void",
       &["ptr", "ptr", "double", "i32", "i32", "i32", "ptr"],
       f(Flag::NONE, Flag::SQLCELL)),
    rt("ts_sqlite_column_count", "double", &["ptr"], Flag::NONE),
    rt("ts_sqlite_column_name", "ptr", &["ptr", "double"], Flag::NONE),

    // One bind per type the compiler already has in hand. That is the whole
    // point of the pair of them: `run(i, name, v)` is three calls and nothing
    // between them, where a signature read at run time would be a switch each.
    // Where a parameter is. A named one is resolved by name, with the prefix
    // and without, and an anonymous one is found by counting the parameters
    // sqlite gives no name to: node binds the named object first and fills
    // what is left in order.
    rt("ts_sqlite_bind_index", "double", &["ptr", "ptr"], Flag::NONE),
    rt("ts_sqlite_anon_index", "double", &["ptr", "double"], Flag::NONE),
    rt("ts_sqlite_bind_null", "void", &["ptr", "double"], Flag::NONE),
    rt("ts_sqlite_bind_int", "void", &["ptr", "double", "double"], Flag::NONE),
    rt("ts_sqlite_bind_double", "void", &["ptr", "double", "double"], Flag::NONE),
    rt("ts_sqlite_bind_text", "void", &["ptr", "double", "ptr"], Flag::NONE),
    rt("ts_sqlite_bind_blob", "void", &["ptr", "double", "ptr"], Flag::NONE),
    rt("ts_sqlite_bind_bigint", "void", &["ptr", "double", "ptr"], Flag::NONE),
    rt("ts_sqlite_bind_cell", "void", &["ptr", "double", "ptr"], f(Flag::NONE, Flag::SQLCELL)),

    rt("ts_sqlite_begin", "void", &["ptr", "double"], Flag::NONE),
    rt("ts_sqlite_step", "i32", &["ptr"], Flag::NONE),
    rt("ts_sqlite_reset_keep", "void", &["ptr"], Flag::NONE),
    rt("ts_sqlite_stmt_close", "void", &["ptr"], Flag::NONE),
    rt("ts_sqlite_stmt_sql", "ptr", &["ptr"], Flag::NONE),
    rt("ts_sqlite_stmt_expanded", "ptr", &["ptr"], Flag::NONE),
    rt("ts_sqlite_changes", "double", &["ptr"], Flag::NONE),
    rt("ts_sqlite_last_rowid", "double", &["ptr"], Flag::NONE),

    rt("ts_sqlite_stat", "double", &["ptr", "double", "i32"], Flag::NONE),
    rt("ts_sqlite_reset_stats", "void", &["ptr"], Flag::NONE),
    rt("ts_sqlite_set_read_bigints", "void", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_sqlite_set_allow_bare", "void", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_sqlite_set_allow_unknown", "void", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_sqlite_reads_bigints", "i32", &["ptr"], Flag::NOUNWIND),

    // One cell. `col_type` and then the reader its answer names, both emitted
    // at the call: a column a program went on to compare with a number costs
    // the switch and one load rather than a value carrying its own tag for
    // ever.
    rt("ts_sqlite_col_type", "i32", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_sqlite_col_int", "double", &["ptr", "double"], Flag::NONE),
    rt("ts_sqlite_col_double", "double", &["ptr", "double"], Flag::NOUNWIND),
    rt("ts_sqlite_col_bigint", "ptr", &["ptr", "double"], Flag::NONE),
    rt("ts_sqlite_col_text", "ptr", &["ptr", "double"], Flag::NONE),
    rt("ts_sqlite_col_blob", "ptr", &["ptr", "double"], Flag::NONE),

    rt("ts_sqlite_stmt_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_sqlite_stmt_drop", "void", &["ptr"], Flag::NOUNWIND),
];
