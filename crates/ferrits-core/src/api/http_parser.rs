//! node's `HTTPParser`, the binding under `_http_common.js`.
//!
//! What `lib/node/internal/http/common.ts` reads a socket's requests and
//! responses with. Nothing outside `lib/` can name it.

use super::*;

members! {
    // `new HTTPParser()` and `initialize(type, resource, maxHeaderSize,
    // lenient)` in one: 1 is a request parser and 2 a response parser.
    "ferrits:internal/http_parser" {
        fn create(Num, Num, Num) -> HttpParser = Lower::Rt("ts_http_parser_new", &[At(0), At(1), At(2)]);
        fn isToken(Str) -> Bool = Lower::Rt("ts_http_is_token", &[At(0)]);
        fn invalidHeaderChar(Str, Bool) -> Bool = Lower::Rt("ts_http_invalid_header_char", &[At(0), At(1)]);
    }

    "HTTPParser.prototype" {
        fn initialize(Num, Num, Num) -> Void =
            Lower::Rt("ts_http_parser_initialize", &[Recv, At(0), At(1), At(2)]);
        // The bytes, as many messages as they hold. `onHeaders` reads the
        // head through the readings below and answers 0, 1 where no body
        // follows whatever the framing says, or 2 for that and an upgrade.
        // The answer is how many bytes were consumed, which stops short at
        // an upgrade, or -1 with `errorCode` saying why.
        fn execute(Bytes, (Fn() -> Num), (Fn(Buffer) -> Void), (Fn() -> Void)) -> Num =
            Lower::Rt("ts_http_parser_execute", &[Recv, At(0), At(1), At(2), At(3)]);
        // The end of the stream: a body read until it is complete, and a
        // message part-way through is `HPE_INVALID_EOF_STATE`.
        fn finish((Fn() -> Void)) -> Num = Lower::Rt("ts_http_parser_finish", &[Recv, At(0)]);
        prop versionMajor() -> Num = Lower::Rt("ts_http_parser_version_major", &[Recv]);
        prop versionMinor() -> Num = Lower::Rt("ts_http_parser_version_minor", &[Recv]);
        prop method() -> Str = Lower::Rt("ts_http_parser_method", &[Recv]);
        prop url() -> Str = Lower::Rt("ts_http_parser_url", &[Recv]);
        prop statusCode() -> Num = Lower::Rt("ts_http_parser_status_code", &[Recv]);
        prop statusMessage() -> Str = Lower::Rt("ts_http_parser_status_message", &[Recv]);
        prop upgrade() -> Bool = Lower::Rt("ts_http_parser_upgrade", &[Recv]);
        prop shouldKeepAlive() -> Bool = Lower::Rt("ts_http_parser_keep_alive", &[Recv]);
        prop headerFlags() -> Num = Lower::Rt("ts_http_parser_header_flags", &[Recv]);
        // Name and value in turn, as written: node's raw header list.
        prop headers() -> [Str] = Lower::Rt("ts_http_parser_headers", &[Recv]);
        prop hasTrailers() -> Bool = Lower::Rt("ts_http_parser_has_trailers", &[Recv]);
        prop trailers() -> [Str] = Lower::Rt("ts_http_parser_trailers", &[Recv]);
        prop errorCode() -> Str = Lower::Rt("ts_http_parser_error_code", &[Recv]);
        prop errorReason() -> Str = Lower::Rt("ts_http_parser_error_reason", &[Recv]);
        // How far the last `execute` got, which an error's `bytesParsed` is.
        prop consumed() -> Num = Lower::Rt("ts_http_parser_consumed", &[Recv]);
    }
}
