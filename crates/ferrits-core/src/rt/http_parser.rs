//! node's `HTTPParser`, in `runtime/http_parser.c`.
//!
//! `execute` and `finish` call the program's functions, which may throw, so
//! neither is `nounwind`; the readings are.

use super::{Flag, Rt, rt};

const R: Flag = Flag::NOUNWIND;

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_http_parser_new", "ptr", &["double", "double", "double"], R),
    rt("ts_http_parser_initialize", "void", &["ptr", "double", "double", "double"], R),
    rt("ts_http_parser_execute", "double", &["ptr", "ptr", "ptr", "ptr", "ptr"], Flag::NONE),
    rt("ts_http_parser_finish", "double", &["ptr", "ptr"], Flag::NONE),
    rt("ts_http_parser_version_major", "double", &["ptr"], R),
    rt("ts_http_parser_version_minor", "double", &["ptr"], R),
    rt("ts_http_parser_status_code", "double", &["ptr"], R),
    rt("ts_http_parser_upgrade", "i32", &["ptr"], R),
    rt("ts_http_parser_keep_alive", "i32", &["ptr"], R),
    rt("ts_http_parser_header_flags", "double", &["ptr"], R),
    rt("ts_http_parser_consumed", "double", &["ptr"], R),
    rt("ts_http_parser_method", "ptr", &["ptr"], R),
    rt("ts_http_parser_url", "ptr", &["ptr"], R),
    rt("ts_http_parser_status_message", "ptr", &["ptr"], R),
    rt("ts_http_parser_headers", "ptr", &["ptr"], R),
    rt("ts_http_parser_has_trailers", "i32", &["ptr"], R),
    rt("ts_http_parser_trailers", "ptr", &["ptr"], R),
    rt("ts_http_parser_error_code", "ptr", &["ptr"], R),
    rt("ts_http_parser_error_reason", "ptr", &["ptr"], R),
    rt("ts_http_parser_dup", "void", &["ptr"], R),
    rt("ts_http_parser_drop", "void", &["ptr"], R),
    rt("ts_http_is_token", "i32", &["ptr"], R),
    rt("ts_http_invalid_header_char", "i32", &["ptr", "i32"], R),
];
