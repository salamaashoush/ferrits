//! `URL` and `URLSearchParams`, and `node:url`'s two path helpers.
//!
//! The parser is `ada`, vendored under `runtime/vendor`. It is not the fastest
//! of the three measured in the notice beside it: WebKit's own parser, which
//! is what bun answers with, is 205 nanoseconds a URL against ada's 271 in
//! plain C and node's 366 through its wrapper, on distinct inputs so nothing
//! can cache. What ada is, is the one node ships, so what a URL answers here
//! is what node answers by construction rather than by chasing the tail: IPv4
//! shorthand radix rules, the six percent-encoding sets, `file:` URLs and
//! IDNA. WebKit's is not extractable as a library, and a hand-written parser
//! puts that whole tail here.
//!
//! Every component is settable, which is the first write half in this table:
//! `url.hash = "x"` is a call rather than a store, because a `URL`'s parts are
//! held by the parser and not as fields. A component the standard says cannot
//! hold what it was given is left as it was, which is what both engines do
//! rather than throwing.
//!
//! `url.searchParams` is one object per URL for as long as anything holds it,
//! and mutating it rewrites the query. Both halves of that are observable, so
//! `runtime/url.c` counts the link in one direction and clears the other.

use super::*;

/// `fileURLToPath` takes a string or a `URL`, which is a union the table
/// cannot spell. Both answer the same thing and the lowering is what turns a
/// `URL` into the string the helper reads.
fn file_url_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    match r.args().first().map(Ty::inner) {
        Some(Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) | Ty::Url) => Ok(Ty::Str),
        Some(other) => Err(format!(
            "`fileURLToPath` takes a `file:` URL, as a string or a `URL`, and this \
             is a `{other}`"
        )),
        None => Err("`fileURLToPath` needs a URL".into()),
    }
}

members! {
    "url" {
        // `fileURLToPath(import.meta.url)` is how an ESM program finds a
        // file beside itself, which is what makes these two worth having:
        // they are string work rather than a protocol.
        //
        // Node takes a string or a `URL` for the first, which is a union the
        // table cannot spell, so the parameter is `_` and the rule says which
        // two it means. The scheme, the host and an encoded `/` are all
        // refused with node's own messages.
        fn fileURLToPath(_) -> Str from file_url_ty =
            Lower::Custom(crate::build::lower::url::file_url_to_path);
        fn pathToFileURL(Str) -> Url = Lower::Rt("ts_path_to_file_url", &[At(0)]);
    }

    "URL" {
        fn createObjectURL(Blob) -> Str = Lower::Rt("ts_url_create_object_url", &[At(0)]);
        fn revokeObjectURL(Str) -> Void = Lower::Rt("ts_url_revoke_object_url", &[At(0)]);
    }

    "URL.prototype" {
        prop href() -> Str = Lower::Rt("ts_url_href", &[Recv]);
        prop protocol() -> Str = Lower::Rt("ts_url_protocol", &[Recv]);
        prop username() -> Str = Lower::Rt("ts_url_username", &[Recv]);
        prop password() -> Str = Lower::Rt("ts_url_password", &[Recv]);
        prop host() -> Str = Lower::Rt("ts_url_host", &[Recv]);
        prop hostname() -> Str = Lower::Rt("ts_url_hostname", &[Recv]);
        prop port() -> Str = Lower::Rt("ts_url_port", &[Recv]);
        prop pathname() -> Str = Lower::Rt("ts_url_pathname", &[Recv]);
        prop search() -> Str = Lower::Rt("ts_url_search", &[Recv]);
        prop hash() -> Str = Lower::Rt("ts_url_hash", &[Recv]);
        // Read-only, and a scheme with no origin serialises as the string
        // "null", which is the standard's opaque origin rather than a missing
        // value: `new URL("mailto:a@b.c").origin` is four characters.
        prop origin() -> Str = Lower::Rt("ts_url_origin", &[Recv]);
        // One object per URL, so `u.searchParams === u.searchParams` is true
        // and what a program does to it reaches the query it came from.
        prop searchParams() -> SearchParams =
            Lower::Rt("ts_url_search_params", &[Recv]);

        set href(Str) -> Void = Lower::Rt("ts_url_set_href", &[Recv, At(0)]);
        set protocol(Str) -> Void = Lower::Rt("ts_url_set_protocol", &[Recv, At(0)]);
        set username(Str) -> Void = Lower::Rt("ts_url_set_username", &[Recv, At(0)]);
        set password(Str) -> Void = Lower::Rt("ts_url_set_password", &[Recv, At(0)]);
        set host(Str) -> Void = Lower::Rt("ts_url_set_host", &[Recv, At(0)]);
        set hostname(Str) -> Void = Lower::Rt("ts_url_set_hostname", &[Recv, At(0)]);
        set port(Str) -> Void = Lower::Rt("ts_url_set_port", &[Recv, At(0)]);
        set pathname(Str) -> Void = Lower::Rt("ts_url_set_pathname", &[Recv, At(0)]);
        set search(Str) -> Void = Lower::Rt("ts_url_set_search", &[Recv, At(0)]);
        set hash(Str) -> Void = Lower::Rt("ts_url_set_hash", &[Recv, At(0)]);

        fn toString() -> Str = Lower::Rt("ts_url_href", &[Recv]);
        fn toJSON() -> Str = Lower::Rt("ts_url_href", &[Recv]);
    }

    "URLSearchParams.prototype" {
        prop size() -> Num = Lower::Rt("ts_params_size", &[Recv]);

        fn append(Str, Str) -> Void =
            Lower::Rt("ts_params_append", &[Recv, At(0), At(1)]);
        fn set(Str, Str) -> Void = Lower::Rt("ts_params_set", &[Recv, At(0), At(1)]);
        // The second argument narrows what goes, which is the revision of the
        // standard both engines have. Whether it was written is its own
        // argument, because `delete(k, "")` is not `delete(k)`.
        opt1 delete(Str, Str) -> Void =
            Lower::Rt("ts_params_delete", &[Recv, At(0), AtOr(1, S("")), Given]);
        opt1 has(Str, Str) -> Bool =
            Lower::Rt("ts_params_has", &[Recv, At(0), AtOr(1, S("")), Given]);
        // `null` rather than `undefined` for a name that is not there, which
        // is what the standard says and what a program can tell apart.
        fn get(Str) -> (Null<Str>) = Lower::Rt("ts_params_get", &[Recv, At(0)]);
        fn getAll(Str) -> ([Str]) = Lower::Rt("ts_params_get_all", &[Recv, At(0)]);
        fn sort() -> Void = Lower::Rt("ts_params_sort", &[Recv]);
        fn toString() -> Str = Lower::Rt("ts_params_to_string", &[Recv]);

        // The three snapshots, which are the two arrays the runtime builds and
        // the zip of them. A tuple is a layout the compiler lays out and the
        // runtime knows nothing about, so `entries` is `Custom` for the same
        // reason `map.entries()` is.
        fn keys() -> (Iter<Str>) = Lower::Custom(crate::build::lower::url::iterate);
        fn values() -> (Iter<Str>) = Lower::Custom(crate::build::lower::url::iterate);
        fn entries() -> (Iter<(Tuple<Str, Str>)>) = Lower::Custom(crate::build::lower::url::iterate);

        // The value first and the name second, which is the standard's order
        // and the opposite of the one a reader expects. It is `Custom` because
        // it is a loop around a closure rather than a call: the two snapshots
        // are walked together the way `entries` zips them.
        fn forEach((Fn(Str, Str) -> Void)) -> Void = Lower::Custom(crate::build::lower::url::for_each);
    }
}
