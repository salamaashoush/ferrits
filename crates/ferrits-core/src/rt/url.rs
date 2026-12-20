//! `URL` and `URLSearchParams`.

use super::{Flag, Rt, rt};

pub(super) static MEMBERS: &[Rt] = &[
    // `URL` and `URLSearchParams`, over the parser node ships. Only the
    // constructor throws, and only for input the standard says is not a URL.
    rt("ts_url_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_new", "ptr", &["ptr", "ptr"], Flag::NONE),
    // Node's own two. Both can throw: a scheme that is not `file:`, a host
    // this platform has nowhere to put, and an encoded `/` are each a
    // `TypeError` with node's own words.
    rt("ts_file_url_to_path", "ptr", &["ptr"], Flag::NONE),
    rt("ts_path_to_file_url", "ptr", &["ptr"], Flag::NONE),
    rt("ts_url_can_parse", "i32", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_parse", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_create_object_url", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_revoke_object_url", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_href", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_protocol", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_username", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_password", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_host", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_hostname", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_port", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_pathname", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_search", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_hash", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_url_origin", "ptr", &["ptr"], Flag::NOUNWIND),
    // A component the standard says cannot hold what it was given is left as
    // it was rather than refused, which is what both engines do.
    rt("ts_url_set_href", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_protocol", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_username", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_password", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_host", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_hostname", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_port", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_pathname", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_search", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_set_hash", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_url_search_params", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_new", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_append", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_params_fill_record", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_params_fill_from", "void", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_params_fill_lists", "void", &["ptr", "ptr"], Flag::NONE),
    rt("ts_params_set", "void", &["ptr", "ptr", "ptr"], Flag::NOUNWIND),
    // `delete` and `has` each have a one-argument and a two-argument form, and
    // which one a call is cannot be read off the values: `delete(k, "")` is
    // not `delete(k)`. The count goes over as its own argument.
    rt("ts_params_delete", "void", &["ptr", "ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_params_has", "i32", &["ptr", "ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_params_get", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_params_get_all", "ptr", &["ptr", "ptr"], Flag::NOUNWIND),
    rt("ts_params_sort", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_size", "double", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_to_string", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_keys", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_params_values", "ptr", &["ptr"], Flag::NOUNWIND),
];
