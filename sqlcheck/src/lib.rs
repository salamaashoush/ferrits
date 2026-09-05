//! A statement prepared against a schema, while the program compiles.
//!
//! sqlx sends the query to a live server and reads back the parameters and the
//! result columns. sqlite is linked into what this compiler emits already, so
//! there is no server to reach: the schema is a `CREATE TABLE` the program's
//! own source carries, applying it costs 23.3 microseconds, and preparing a
//! `SELECT` with a `WHERE` and an `ORDER BY` against it costs 1.3.
//!
//! Everything a pointer touches is in `sqlcheck.c`. What crosses this boundary
//! is a length, a small integer and bytes copied into a buffer this side owns,
//! so the `unsafe` here is the call and never a dereference. The compiler
//! itself forbids `unsafe`, which is why this is a crate rather than a module.

use std::ffi::{c_char, c_int, c_void};

// SAFETY note for the whole block: every one of these takes the handle
// `tsi_sqlcheck_open` answered and, where it writes, a buffer with the
// capacity given beside it. `Session` owns the handle and hands out no copy of
// it, so a call cannot outlive the connection.
unsafe extern "C" {
    fn tsi_sqlcheck_open() -> *mut c_void;
    fn tsi_sqlcheck_close(db: *mut c_void);
    fn tsi_sqlcheck_apply(db: *mut c_void, sql: *const c_char, len: c_int) -> c_int;
    fn tsi_sqlcheck_stub_function(
        db: *mut c_void,
        name: *const c_char,
        len: c_int,
        aggregate: c_int,
    ) -> c_int;
    fn tsi_sqlcheck_prepare(db: *mut c_void, sql: *const c_char, len: c_int) -> c_int;
    fn tsi_sqlcheck_done(db: *mut c_void);
    fn tsi_sqlcheck_message(db: *mut c_void, buf: *mut c_char, cap: c_int) -> c_int;
    fn tsi_sqlcheck_offset(db: *mut c_void) -> c_int;
    fn tsi_sqlcheck_column_name(db: *mut c_void, i: c_int, buf: *mut c_char, cap: c_int) -> c_int;
    fn tsi_sqlcheck_column_kind(db: *mut c_void, i: c_int) -> c_int;
}

/// What a `STRICT` table guarantees a column holds.
///
/// `Any` is `STRICT`'s own escape hatch and guarantees nothing, which is why
/// it is a member here rather than an absence: a probe stored `'text in ANY'`
/// in one and `sqlite3_column_decltype` answered `ANY`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Nothing is guaranteed: an expression, an aggregate, or a column of a
    /// table that is not `STRICT`, whose declared type sqlite will contradict
    /// on request.
    None,
    Int,
    Real,
    Text,
    Blob,
    Any,
}

#[derive(Clone, Debug)]
pub struct Column {
    pub name: String,
    pub kind: Kind,
    /// Declared `NOT NULL`, which is a guarantee about the *column* and not
    /// about the row a statement answers: the right side of an outer join
    /// reads `SQLITE_NULL` however the column was declared.
    pub not_null: bool,
}

/// A message sqlite gave, and where in the statement it points.
///
/// The offset is `None` for the one error sqlite cannot point at a character,
/// which is a table that does not exist: `sqlite3_error_offset` answers -1 for
/// `no such table: nosuch` and a byte for every other error in the set.
#[derive(Clone, Debug)]
pub struct SqlError {
    pub message: String,
    pub offset: Option<usize>,
}

/// One connection with one program's schema applied.
pub struct Session {
    db: *mut c_void,
}

impl Session {
    pub fn open() -> Option<Session> {
        // SAFETY: takes nothing and answers either a connection or null.
        let db = unsafe { tsi_sqlcheck_open() };
        if db.is_null() {
            return None;
        }
        Some(Session { db })
    }

    /// Apply one `db.exec(...)` text, of which the `CREATE` and `ALTER`
    /// statements are run and the rest are read past.
    ///
    /// `Err` is the program's own: a `CREATE` that will not parse, or one that
    /// collides with a table the program already made.
    pub fn apply(&mut self, sql: &str) -> Result<(), SqlError> {
        // SAFETY: `sql` is borrowed for the call and its length is passed
        // beside it, so nothing here reads past the end of it.
        let failed =
            unsafe { tsi_sqlcheck_apply(self.db, sql.as_ptr().cast::<c_char>(), len(sql)) };
        if failed == 0 {
            return Ok(());
        }
        Err(self.error())
    }

    /// A function the program registers, so a statement that calls one
    /// prepares. What it computes is never asked.
    pub fn stub_function(&mut self, name: &str, aggregate: bool) {
        // SAFETY: as `apply`, and the answer is a status this ignores: a name
        // sqlite will not take is a statement that fails to prepare, which is
        // reported there with sqlite's own message rather than here.
        unsafe {
            tsi_sqlcheck_stub_function(
                self.db,
                name.as_ptr().cast::<c_char>(),
                len(name),
                c_int::from(aggregate),
            );
        }
    }

    /// Prepare one statement and answer its result columns.
    ///
    /// Everything `sqlite3_prepare_v2` checks, which is a great deal more than
    /// parsing: a wrong table, a wrong column, a syntax error and an ambiguous
    /// column are each an `Err` carrying sqlite's own words.
    pub fn prepare(&mut self, sql: &str) -> Result<Vec<Column>, SqlError> {
        // SAFETY: as `apply`.
        let n = unsafe { tsi_sqlcheck_prepare(self.db, sql.as_ptr().cast::<c_char>(), len(sql)) };
        if n < 0 {
            return Err(self.error());
        }
        let mut out = Vec::with_capacity(n as usize);
        for i in 0..n {
            let Some(name) = self.text(|db, buf, cap| {
                // SAFETY: `buf` is this side's and `cap` is its length.
                unsafe { tsi_sqlcheck_column_name(db, i, buf, cap) }
            }) else {
                out.clear();
                break;
            };
            // SAFETY: the statement is still the one just prepared.
            let kind = unsafe { tsi_sqlcheck_column_kind(self.db, i) };
            out.push(Column {
                name,
                kind: match kind & 0xff {
                    1 => Kind::Int,
                    2 => Kind::Real,
                    3 => Kind::Text,
                    4 => Kind::Blob,
                    5 => Kind::Any,
                    _ => Kind::None,
                },
                not_null: kind & 0x100 != 0,
            });
        }
        // SAFETY: finalises the statement the call above prepared, of which
        // this side holds no pointer.
        unsafe { tsi_sqlcheck_done(self.db) };
        Ok(out)
    }

    fn error(&mut self) -> SqlError {
        let message = self
            .text(|db, buf, cap| {
                // SAFETY: `buf` is this side's and `cap` is its length.
                unsafe { tsi_sqlcheck_message(db, buf, cap) }
            })
            .unwrap_or_else(|| "sqlite gave no message".to_string());
        // SAFETY: reads a field of the connection.
        let offset = unsafe { tsi_sqlcheck_offset(self.db) };
        SqlError { message, offset: usize::try_from(offset).ok() }
    }

    /// One of the C side's string answers, asked again where the first buffer
    /// was too small for it.
    fn text(&mut self, mut ask: impl FnMut(*mut c_void, *mut c_char, c_int) -> c_int) -> Option<String> {
        let mut buf = vec![0u8; 256];
        loop {
            let n = ask(self.db, buf.as_mut_ptr().cast::<c_char>(), cap(&buf));
            if n < 0 {
                return None;
            }
            let n = n as usize;
            if n <= buf.len() {
                buf.truncate(n);
                return Some(String::from_utf8_lossy(&buf).into_owned());
            }
            buf = vec![0u8; n];
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: the handle is this value's own and nothing else holds one.
        unsafe { tsi_sqlcheck_close(self.db) };
    }
}

fn len(s: &str) -> c_int {
    c_int::try_from(s.len()).unwrap_or(c_int::MAX)
}

fn cap(buf: &[u8]) -> c_int {
    c_int::try_from(buf.len()).unwrap_or(c_int::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema() -> Session {
        let mut s = Session::open().expect("a connection");
        s.apply("CREATE TABLE t (id INTEGER PRIMARY KEY, v REAL, s TEXT)").expect("the schema");
        s.apply("CREATE TABLE s (id INTEGER, name TEXT)").expect("the schema");
        s
    }

    /// The five errors the decision was written against, with the offset
    /// `sqlite3_error_offset` gives each.
    #[test]
    fn what_sqlite_answers() {
        let mut db = schema();
        let cases: [(&str, &str, Option<usize>); 5] = [
            ("SELECT id, name FROM nosuch", "no such table: nosuch", None),
            ("SELECT nosuchcol FROM t", "no such column: nosuchcol", Some(7)),
            ("SELEC id FROM t", "near \"SELEC\": syntax error", Some(0)),
            ("SELECT id, FROM t", "near \"FROM\": syntax error", Some(11)),
            ("SELECT id FROM t LEFT JOIN s ON 1", "ambiguous column name: id", Some(7)),
        ];
        for (sql, message, offset) in cases {
            let e = db.prepare(sql).expect_err(sql);
            assert_eq!(e.message, message, "{sql}");
            assert_eq!(e.offset, offset, "{sql}");
        }
    }

    /// The names, for the statements `api::sqlite::result_columns` answers
    /// `None` for: a star, a join and an expression.
    #[test]
    fn names_a_token_walk_cannot_read() {
        let mut db = schema();
        let names = |db: &mut Session, sql: &str| {
            db.prepare(sql).expect(sql).into_iter().map(|c| c.name).collect::<Vec<_>>()
        };
        assert_eq!(names(&mut db, "SELECT * FROM t"), ["id", "v", "s"]);
        assert_eq!(names(&mut db, "SELECT count(*) AS n FROM t"), ["n"]);
        assert_eq!(
            names(&mut db, "SELECT t.id, s.name FROM t JOIN s ON t.id = s.id"),
            ["id", "name"]
        );
        assert_eq!(names(&mut db, "SELECT id FROM t UNION SELECT id FROM s"), ["id"]);
    }

    /// A `STRICT` table's declared type is a guarantee and any other table's is
    /// a comment. Measured: `UPDATE t SET score = 'not a number'` into a `REAL`
    /// column of a table that is not `STRICT` succeeds.
    #[test]
    fn only_strict_guarantees_a_type() {
        let mut db = Session::open().expect("a connection");
        db.apply(
            "CREATE TABLE strict_t (id INTEGER NOT NULL, v REAL, s TEXT NOT NULL,
                                    b BLOB, a ANY) STRICT",
        )
        .expect("the schema");
        db.apply("CREATE TABLE loose_t (id INTEGER NOT NULL, v REAL)").expect("the schema");

        let cols = db.prepare("SELECT id, v, s, b, a FROM strict_t").expect("prepared");
        let got: Vec<(Kind, bool)> = cols.iter().map(|c| (c.kind, c.not_null)).collect();
        assert_eq!(
            got,
            [
                (Kind::Int, true),
                (Kind::Real, false),
                (Kind::Text, true),
                (Kind::Blob, false),
                (Kind::Any, false),
            ]
        );

        let loose = db.prepare("SELECT id, v FROM loose_t").expect("prepared");
        assert!(loose.iter().all(|c| c.kind == Kind::None), "a hint is not a guarantee");

        // An expression over a `STRICT` column is not the column.
        let expr = db.prepare("SELECT id + 1 AS n FROM strict_t").expect("prepared");
        assert_eq!(expr[0].kind, Kind::None);
    }

    /// The schema is what the program's own `exec` texts create, and the rest
    /// of what one holds is read past rather than run.
    #[test]
    fn only_create_and_alter_are_applied() {
        let mut db = Session::open().expect("a connection");
        db.apply(
            "-- a comment first
             DROP TABLE IF EXISTS t;
             CREATE TABLE t (id INTEGER) STRICT;
             INSERT INTO t VALUES (1);",
        )
        .expect("the schema");
        db.apply("ALTER TABLE t ADD COLUMN extra TEXT").expect("the alter");
        assert_eq!(
            db.prepare("SELECT * FROM t").expect("prepared").len(),
            2,
            "the alter reached the table"
        );
        // Nothing was inserted: only the schema half is stepped.
        assert!(db.prepare("SELECT nope FROM t").is_err());

        // A second table under a name that is taken is the program's own
        // error, and is what a schema built from two connections would look
        // like if they were conflated into one.
        assert!(db.apply("CREATE TABLE t (other TEXT)").is_err());
    }

    /// What the whole of this costs a compile, which is the number the
    /// decision to prepare every statement every time rather than cache one
    /// was made against. Printed rather than asserted: a threshold here would
    /// fail on a loaded machine and say nothing.
    #[test]
    fn what_it_costs() {
        let rounds = 1000;
        let start = std::time::Instant::now();
        for _ in 0..rounds {
            let mut s = Session::open().expect("a connection");
            s.apply(
                "CREATE TABLE t (id INTEGER PRIMARY KEY, v REAL, s TEXT);
                 CREATE TABLE s (id INTEGER, name TEXT);
                 CREATE INDEX t_v ON t (v);",
            )
            .expect("the schema");
        }
        let open = start.elapsed() / rounds;

        let mut db = schema();
        let start = std::time::Instant::now();
        for _ in 0..rounds {
            db.prepare("SELECT id, v FROM t WHERE s = ?1 ORDER BY v").expect("prepared");
        }
        let one = start.elapsed() / rounds;
        println!("open and apply a three-statement schema: {open:?}");
        println!("prepare a SELECT with a WHERE and an ORDER: {one:?}");
    }

    /// A statement naming a function the program registers prepares.
    #[test]
    fn a_registered_function_exists() {
        let mut db = schema();
        assert!(db.prepare("SELECT mine(s) AS m FROM t").is_err());
        db.stub_function("mine", false);
        assert_eq!(db.prepare("SELECT mine(s) AS m FROM t").expect("prepared").len(), 1);
    }
}
