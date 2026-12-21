//! `ferrits:sql`'s postgres half, over `runtime/pg.c`.
//!
//! Nothing here takes or answers a row, for the reason `src/rt/sqlite.rs` says:
//! a row is built where the column list is known, which is at the call, so what
//! the runtime is asked for is one field at a time and the loop that would have
//! walked them does not exist.

use super::{Flag, Rt, f, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // The pool. Everything about the connection is in the URL, which the
    // runtime parses because it is what the socket needs rather than what the
    // program wrote; `max` is how many of them there may be and defaults to
    // one, so `new SQL(url)` opens exactly one socket.
    //
    // The first is opened here rather than at the first query, so a URL that
    // will not connect says so where it was written.
    rt("ts_pg_pool_new", "ptr", &["ptr", "double"], Flag::NONE),
    rt("ts_pg_close", "void", &["ptr"], Flag::NONE),
    rt("ts_pg_pool_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_pg_pool_drop", "void", &["ptr"], Flag::NOUNWIND),
    // One of its connections, held by the program rather than by a query, and
    // the way one goes back. `begin` releases on both ways out; `reserve`
    // leaves that to the program.
    rt("ts_pg_reserve", "ptr", &["ptr"], Flag::NONE),
    // `LISTEN` and its other half. One connection out of the pool carries
    // every channel a program listens on, because `LISTEN` is per session and
    // postgres sends every channel's notifications down the one it was asked
    // on; the loop reads it, so it is never a connection a query runs on.
    //
    // The channel crosses as a value rather than as a literal, which is where
    // this differs from `copy`'s table name: quoting an identifier is total,
    // so `write_ident` is a complete escape and there is nothing a name could
    // carry that would reach the statement.
    rt("ts_pg_listen", "void", &["ptr", "ptr", "ptr"], f(Flag::NONE, Flag::LOOP)),
    rt("ts_pg_unlisten", "void", &["ptr", "ptr"], f(Flag::NONE, Flag::LOOP)),
    rt("ts_pg_release", "void", &["ptr"], Flag::NONE),
    rt("ts_pg_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_pg_drop", "void", &["ptr"], Flag::NOUNWIND),
    // Whether a query can have a connection now, and a promise that settles
    // when one is released.
    //
    // These are the whole of the waiting, and they are two calls rather than
    // one because the common answer is yes: an `async` body tests, and only a
    // body that finds the pool full suspends. A query that cannot suspend, in
    // a script, does not test at all and is told by name where the pool is
    // full.
    rt("ts_pg_pool_ready", "i32", &["ptr"], Flag::NONE),
    rt("ts_pg_pool_wait", "ptr", &["ptr"], Flag::NONE),
    rt("ts_pg_stmt_ready", "i32", &["ptr"], Flag::NONE),
    rt("ts_pg_stmt_wait", "ptr", &["ptr"], Flag::NONE),

    // Parse and Describe, once, so the parameter and column types are known
    // before the first Bind and the result format can be chosen per column.
    rt("ts_pg_prepare", "ptr", &["ptr", "ptr"], Flag::NONE),
    // The same on a connection the program is holding, which does not roam and
    // so needs neither the text nor the record of where it has been parsed.
    rt("ts_pg_conn_prepare", "ptr", &["ptr", "ptr"], Flag::NONE),
    // The same, prepared once per query in the program: a tagged template's
    // text is a constant, so the connection keeps what each one prepared under
    // the interned literal's own address. Preparing it every time would be
    // postgres's parse and plan every time, and it put 190 microseconds of
    // planning into the `SELECT` this was measured on.
    rt("ts_pg_prepare_cached", "ptr", &["ptr", "ptr"], Flag::NONE),
    // The same for a query written on the pool: a connection borrowed for the
    // conversation and the statement *that* connection's cache answers. The
    // cache is per connection on purpose, because two coroutines running one
    // template have to find two cursors and not one.
    rt("ts_pg_query", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_pg_stmt_close", "void", &["ptr"], Flag::NONE),
    rt("ts_pg_stmt_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_pg_stmt_drop", "void", &["ptr"], Flag::NOUNWIND),

    // One bind each, from the type the compiler already has, which is the
    // whole argument: `stmt.run(i, name, v)` is three calls and nothing
    // between them.
    rt("ts_pg_bind_reset", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_pg_bind_null", "void", &["ptr"], Flag::NONE),
    rt("ts_pg_bind_int", "void", &["ptr", "double"], Flag::NONE),
    rt("ts_pg_bind_double", "void", &["ptr", "double"], Flag::NONE),
    rt("ts_pg_bind_text", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_pg_bind_bool", "void", &["ptr", "i32"], Flag::NONE),
    rt("ts_pg_bind_bytes", "void", &["ptr", "ptr"], Flag::NONE),
    // An array as one parameter, in postgres's own text form. `id = ANY($1)`
    // is one statement whatever it holds, where the `IN ($1, $2, $3)` bun
    // writes is a different one for every length.
    rt("ts_pg_bind_nums", "void", &["ptr", "ptr", "i32"], Flag::NONE),
    rt("ts_pg_bind_texts", "void", &["ptr", "ptr", "i32"], Flag::NONE),

    rt("ts_pg_execute", "void", &["ptr"], Flag::NONE),
    // The simple query protocol, for a text that takes no parameters and has
    // no plan worth keeping: `exec`, and the three words `begin` sends.
    rt("ts_pg_simple", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_pg_pool_simple", "void", &["ptr", "ptr"], Flag::NONE),
    // Transaction / savepoint control on a held `SQLConnection`.
    rt("ts_pg_conn_begin", "i64", &["ptr"], Flag::NONE),
    rt("ts_pg_conn_commit", "void", &["ptr", "i64"], Flag::NONE),
    rt("ts_pg_conn_rollback", "void", &["ptr", "i64"], Flag::NONE),
    // The same query with the socket on a pool thread, for a body that can
    // suspend. What comes back is a promise of nothing: the rows are built by
    // the emitted code afterwards out of the buffer this filled, because a
    // pool thread may not build one.
    rt("ts_pg_execute_async", "ptr", &["ptr"], Flag::NONE),

    // The same statement sent many times without waiting for each answer,
    // which is the only large number left in this area: 13.10 microseconds a
    // row against 1.91, measured, because every call above is one round trip
    // and a round trip is 18.3. `runtime/pg.c` says why the batch is bounded.
    rt("ts_pg_pipeline_begin", "void", &["ptr"], Flag::NONE),
    rt("ts_pg_queue", "void", &["ptr"], Flag::NONE),
    rt("ts_pg_pipeline_end", "double", &["ptr"], Flag::NONE),

    // `COPY t (a, b) FROM STDIN`, which is the fastest way rows go into
    // postgres: no `Bind`, no plan and no round trip a row, because the server
    // reads a stream and puts it straight into the table's pages.
    rt("ts_pg_copy_begin", "void", &["ptr", "ptr"], Flag::NONE),
    // The same, borrowing a connection and handing it back so the rows can be
    // written to it: what the load is written on is a `SQLConnection` either
    // way, and only the borrow differs.
    rt("ts_pg_pool_copy_begin", "ptr", &["ptr", "ptr"], Flag::NONE),
    rt("ts_pg_copy_null", "void", &["ptr"], Flag::NONE),
    rt("ts_pg_copy_num", "void", &["ptr", "double"], Flag::NONE),
    rt("ts_pg_copy_bool", "void", &["ptr", "i32"], Flag::NONE),
    rt("ts_pg_copy_text", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_pg_copy_endrow", "void", &["ptr"], Flag::NONE),
    rt("ts_pg_copy_end", "double", &["ptr"], Flag::NONE),
    rt("ts_pg_step", "i32", &["ptr"], Flag::NONE),
    rt("ts_pg_affected", "double", &["ptr"], Flag::NOUNWIND),

    // What the compiler predicted the result columns are, held against what
    // postgres said once per `prepare`, for the reason
    // `ts_sqlite_pin_columns` exists: every read after it is positional.
    rt("ts_pg_pin_columns", "void", &["ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_pg_column_count", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_pg_column_name", "ptr", &["ptr", "double"], Flag::NONE),

    // One field of the current row, straight out of the socket buffer. Which
    // of these a column takes is settled where the statement was prepared,
    // postgres having declared the type of every result column.
    rt("ts_pg_col_is_null", "i32", &["ptr", "double"], Flag::NONE),
    rt("ts_pg_col_num", "double", &["ptr", "double"], Flag::NONE),
    rt("ts_pg_col_bool", "i32", &["ptr", "double"], Flag::NONE),
    rt("ts_pg_col_text", "ptr", &["ptr", "double"], Flag::NONE),
    // A timestamp as milliseconds since 1970, out of the binary form the pin
    // asked postgres for. Text would have been whatever `DateStyle` says.
    rt("ts_pg_col_date", "double", &["ptr", "double"], Flag::NONE),
    rt("ts_pg_col_bytes", "ptr", &["ptr", "double"], Flag::NONE),
    // Which of the five the cell is, for the row a statement whose text could
    // not be read answers: the type postgres declared and not the value.
    rt("ts_pg_col_kind", "i32", &["ptr", "double"], Flag::NONE),
];
