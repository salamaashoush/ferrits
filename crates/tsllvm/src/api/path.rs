//! `node:path`, the POSIX half, which is the only half this compiles for.
//!
//! Every algorithm is node's own, in `runtime/path.c`. What is here is the
//! signature and which helper it reaches: `join` and `resolve` take any
//! number of segments, so both pack them into an array the runtime walks, and
//! they are not the same function underneath. `join` used to be both, which
//! made `resolve("a", "b")` answer `a/b` where node answers the working
//! directory with `a/b` under it.

use super::*;

members! {
    "path" {
        prop sep() -> Str = Lower::Const(S("/"));
        prop delimiter() -> Str = Lower::Const(S(":"));

        // Variadic, so the segments become an array rather than four declared
        // parameters that a fifth would silently fall off the end of.
        rest join(Str) -> Str = Lower::Custom(crate::build::lower::path::segments);
        rest resolve(Str) -> Str = Lower::Custom(crate::build::lower::path::segments);

        // The suffix is node's second argument and used to be declared and
        // dropped, so `basename("a/b.txt", ".txt")` answered `b.txt`.
        opt1 basename(Str, Str) -> Str =
            Lower::Rt("ts_path_basename", &[At(0), AtOr(1, Lit::Undef)]);
        fn dirname(Str) -> Str = Lower::Rt("ts_path_dirname", &[At(0)]);
        fn extname(Str) -> Str = Lower::Rt("ts_path_extname", &[At(0)]);
        fn normalize(Str) -> Str = Lower::Rt("ts_path_normalize", &[At(0)]);
        fn isAbsolute(Str) -> Bool = Lower::Rt("ts_path_is_absolute", &[At(0)]);
        fn relative(Str, Str) -> Str = Lower::Rt("ts_path_relative", &[At(0), At(1)]);
        fn parse(Str) -> _ from parsed_ty = Lower::Rt("ts_path_parse", &[At(0), Ops]);
        // The inverse of `parse`, which takes an object rather than a string:
        // the five members are read off whatever shape was passed and handed
        // over one by one, so a literal missing three of them and a whole
        // `parse` result both work.
        fn format(Opts) -> Str from format_ty =
            Lower::Custom(crate::build::lower::path::format);
        // Windows has a namespace prefix and POSIX has not, so node's own
        // implementation of this on POSIX is the identity.
        fn toNamespacedPath(Str) -> Str =
            Lower::Custom(crate::build::lower::path::identity);

        // Declared and not built. `matchesGlob` is a pattern language of its
        // own, and this project compiles patterns rather than interpreting
        // them: it belongs beside `src/regex/`, not behind a call.
        fn matchesGlob(Str, Str) -> Bool = Lower::Todo;
    }

    // `path.posix` is this same surface under another name, which is what node
    // does on a POSIX platform: the object is the module. `path.win32` is not
    // here, because answering Windows separators from a program compiled for
    // POSIX would be a second set of algorithms nothing checks.
    "path.posix" {
        prop sep() -> Str = Lower::Const(S("/"));
        prop delimiter() -> Str = Lower::Const(S(":"));
        rest join(Str) -> Str = Lower::Custom(crate::build::lower::path::segments);
        rest resolve(Str) -> Str = Lower::Custom(crate::build::lower::path::segments);
        opt1 basename(Str, Str) -> Str =
            Lower::Rt("ts_path_basename", &[At(0), AtOr(1, Lit::Undef)]);
        fn dirname(Str) -> Str = Lower::Rt("ts_path_dirname", &[At(0)]);
        fn extname(Str) -> Str = Lower::Rt("ts_path_extname", &[At(0)]);
        fn normalize(Str) -> Str = Lower::Rt("ts_path_normalize", &[At(0)]);
        fn isAbsolute(Str) -> Bool = Lower::Rt("ts_path_is_absolute", &[At(0)]);
        fn relative(Str, Str) -> Str = Lower::Rt("ts_path_relative", &[At(0), At(1)]);
        fn parse(Str) -> _ from parsed_ty = Lower::Rt("ts_path_parse", &[At(0), Ops]);
        fn format(Opts) -> Str from format_ty =
            Lower::Custom(crate::build::lower::path::format);
        fn toNamespacedPath(Str) -> Str =
            Lower::Custom(crate::build::lower::path::identity);
        fn matchesGlob(Str, Str) -> Bool = Lower::Todo;
    }
}

fn parsed_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    record::ty(r, "ParsedPath")
}

/// `format` takes an object and the declared parameter cannot say which, so
/// the rule is what checks it: every member has to be one of the five node
/// reads, and each has to be a string.
fn format_ty(r: &mut dyn Ret) -> Result<Ty, String> {
    let Some(arg) = r.args().first().cloned() else {
        return Err("`path.format` needs the object to format".into());
    };
    let Ty::Shape(i) = arg.inner() else {
        return Err(format!(
            "`path.format` takes an object with any of `dir`, `root`, `base`, \
             `name` and `ext`, and this is a `{arg}`"
        ));
    };
    for f in r.fields_of(*i) {
        if !matches!(f.name.as_str(), "dir" | "root" | "base" | "name" | "ext") {
            return Err(format!(
                "`path.format` reads `dir`, `root`, `base`, `name` and `ext`, and \
                 this object has a `{}`",
                f.name
            ));
        }
        if !matches!(f.ty.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_)) {
            return Err(format!("`path.format`'s `{}` has to be a string", f.name));
        }
    }
    Ok(Ty::Str)
}
