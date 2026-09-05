//! A statement parsed by postgres's own parser, while the program compiles.
//!
//! sqlx sends the query to a live server and caches what comes back in a
//! `.sqlx` directory, which is its most complained-about property and is what
//! `reproducible.sh` exists to make impossible here. Postgres has no
//! embeddable form the way sqlite does, so the answer is in two halves: the
//! *syntax* comes from postgres's own parser, extracted as `libpg_query` and
//! linked into the compiler, and the *names and types* come from a binder
//! written here reading the tree this hands back.
//!
//! That split is forced rather than chosen. `pg_query_parse` resolves nothing:
//! `SELECT id FROM nosuch` parses clean, because a parser has no catalogue.
//! What it does give is postgres's own message and its own one-based cursor
//! position for anything it will not take, which is the half no amount of
//! hand-written checking would have got right.
//!
//! Everything a pointer touches is in `pgcheck.c`. What crosses this boundary
//! is a length, a small integer and bytes copied into a buffer this side owns,
//! so the `unsafe` here is the call and never a dereference. The compiler
//! itself forbids `unsafe`, which is why this is a crate rather than a module.

use std::ffi::{c_char, c_int, c_void};

// SAFETY note for the whole block: every one of these takes the handle
// `tsi_pgcheck_open` answered and, where it writes, a buffer with the capacity
// given beside it. `Parser` owns the handle and hands out no copy of it, so a
// call cannot outlive it.
unsafe extern "C" {
    fn tsi_pgcheck_open() -> *mut c_void;
    fn tsi_pgcheck_close(p: *mut c_void);
    fn tsi_pgcheck_parse(p: *mut c_void, sql: *const c_char, len: i64) -> i64;
    fn tsi_pgcheck_tree(p: *mut c_void, out: *mut c_char, cap: i64) -> i64;
    fn tsi_pgcheck_message(p: *mut c_void, out: *mut c_char, cap: c_int) -> c_int;
    fn tsi_pgcheck_cursor(p: *mut c_void) -> c_int;
}

/// What postgres said about a statement it would not take.
///
/// `cursor` is postgres's own `cursorpos`, one-based into the statement and
/// zero where it cannot place the error. It is a *character* position rather
/// than a byte one, which matters for a statement with anything but ASCII in
/// it and is why the caller maps it through the source itself.
#[derive(Clone, Debug)]
pub struct ParseError {
    pub message: String,
    pub cursor: usize,
}

/// One parser, reused for every statement in a compilation.
pub struct Parser {
    p: *mut c_void,
}

impl Parser {
    pub fn open() -> Option<Parser> {
        // SAFETY: takes nothing and answers either a handle or null.
        let p = unsafe { tsi_pgcheck_open() };
        if p.is_null() {
            return None;
        }
        Some(Parser { p })
    }

    /// The parse tree as JSON, or postgres's own complaint.
    ///
    /// Two calls rather than one, so the tree is copied out of the parser's
    /// own memory into a buffer this side sized for it and the statement is
    /// parsed once. A tree is about twenty times the text it came from, so the
    /// allocation is a few kilobytes for a statement somebody wrote by hand.
    pub fn parse(&mut self, sql: &str) -> Result<String, ParseError> {
        let len = i64::try_from(sql.len()).unwrap_or(i64::MAX);
        // SAFETY: the pointer and the length are one `&str`'s, and the handle
        // is this parser's own.
        let n = unsafe { tsi_pgcheck_parse(self.p, sql.as_ptr().cast::<c_char>(), len) };
        if n < 0 {
            return Err(self.error());
        }
        let want = usize::try_from(n).unwrap_or(0);
        let mut buf = vec![0u8; want];
        // SAFETY: the buffer is this side's and the capacity is its own length.
        let got = unsafe { tsi_pgcheck_tree(self.p, buf.as_mut_ptr().cast::<c_char>(), n) };
        buf.truncate(usize::try_from(got).unwrap_or(0));
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    fn error(&mut self) -> ParseError {
        let mut buf = vec![0u8; 512];
        // SAFETY: the buffer is this side's and the capacity is its own length.
        let n = unsafe {
            tsi_pgcheck_message(self.p, buf.as_mut_ptr().cast::<c_char>(), 512)
        };
        buf.truncate(usize::try_from(n).unwrap_or(0));
        // SAFETY: reads a small integer out of the handle.
        let cursor = unsafe { tsi_pgcheck_cursor(self.p) };
        ParseError {
            message: String::from_utf8_lossy(&buf).into_owned(),
            cursor: usize::try_from(cursor).unwrap_or(0),
        }
    }
}

impl Drop for Parser {
    fn drop(&mut self) {
        // SAFETY: the handle is this parser's own and is dropped once.
        unsafe { tsi_pgcheck_close(self.p) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The two halves this crate is for: a tree for what postgres takes, and
    /// postgres's own words and its own cursor for what it does not.
    #[test]
    fn what_postgres_says_about_a_statement() {
        let mut p = Parser::open().expect("a parser");
        let tree = p.parse("SELECT id, name FROM t WHERE id = $1").expect("a tree");
        assert!(tree.contains("SelectStmt"), "{tree}");
        assert!(tree.contains("\"relname\":\"t\""), "{tree}");

        let e = p.parse("SELEC id FROM t").expect_err("a syntax error");
        assert_eq!(e.message, "syntax error at or near \"SELEC\"");
        assert_eq!(e.cursor, 1);

        let e = p.parse("SELECT id, FROM t").expect_err("a syntax error");
        assert_eq!(e.cursor, 12);
    }

    /// A parser has no catalogue, which is the whole reason there is a binder
    /// beside it: this parses clean and names a table nothing has.
    #[test]
    fn a_parser_resolves_no_name() {
        let mut p = Parser::open().expect("a parser");
        assert!(p.parse("SELECT id FROM nosuch").is_ok());
    }
}
