//! `TextDecoder`, `TextEncoder`, the URI escapes and base64.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // `TextDecoder` and `TextEncoder`. Only the constructor throws, and only
    // for a label the Encoding Standard does not have or this does not decode.
    rt("ts_decoder_new", "ptr", &["ptr", "i32", "i32"], Flag::NONE),
    rt("ts_encoder_new", "ptr", &[], Flag::NOUNWIND),
    rt("ts_coder_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_coder_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_coder_encoding", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_coder_fatal", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_coder_ignore_bom", "i32", &["ptr"], Flag::NOUNWIND),
    // A `fatal` decoder throws a TypeError on malformed input, so this is not
    // nounwind either.
    rt("ts_decoder_decode", "ptr", &["ptr", "ptr", "i32"], Flag::NONE),
    rt("ts_encode_utf8", "ptr", &["ptr"], Flag::NOUNWIND),
    // The same encode into a buffer the caller owns, answering a record of two
    // counts. It writes no more than the destination holds, so it cannot fail.
    rt("ts_encode_into", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    // Node's `StringDecoder`, which is the same object and the same decoders
    // under a label set of its own. Only the constructor throws, and only for
    // a name node does not have either.
    rt("ts_strdec_new", "ptr", &["ptr"], Flag::NONE),
    rt("ts_strdec_encoding", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_strdec_write", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_strdec_end", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_strdec_last_char", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_strdec_last_need", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_strdec_last_total", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_strdec_text", "ptr", &["ptr", "ptr", "double"], Flag::NOUNWIND),
    // The URI escapes and the two base64 functions. The `i32` on each pair is
    // which of the two members it is: `encodeURIComponent` escapes the
    // reserved characters and `encodeURI` does not, and `decodeURI` refuses to
    // decode exactly what `encodeURI` refused to escape.
    //
    // Every one of them can throw: a lone surrogate has no UTF-8 to escape
    // and a malformed escape nothing to decode, both a `URIError`, and a
    // string that is not base64 is an `InvalidCharacterError`.
    rt("ts_uri_encode", "ptr", &["ptr", "i32"], Flag::NONE),
    rt("ts_uri_decode", "ptr", &["ptr", "i32"], Flag::NONE),
    rt("ts_base64_encode", "ptr", &["ptr"], Flag::NONE),
    rt("ts_base64_decode", "ptr", &["ptr"], Flag::NONE),
];
