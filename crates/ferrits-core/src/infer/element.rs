//! What reading a position of an indexable value gives, asked once for every
//! syntax that reads one: `x[i]`, `const [a, b] = x`, `[a, b] = x`.
//!
//! `tsc` answers all three with `getIndexedAccessType` under
//! `noUncheckedIndexedAccess`: a position a length is known to cover holds
//! the element, any other may be missing. The three used to answer it each
//! for themselves and disagreed, a match result destructuring in one and
//! not another and `[A, A, ...A[]]` covering its first two in none.

use std::sync::Arc;
use super::*;

/// Which position is read.
#[derive(Clone, Copy)]
pub(super) enum At {
    /// An index written as a literal, `x[1]`.
    Literal(usize),
    /// The `i`th element of an array pattern, which reads past the end of a
    /// tuple as `undefined` where a literal index is an error.
    Pattern(usize),
    /// An index the program computes.
    Computed,
}

impl At {
    fn position(self) -> Option<usize> {
        match self {
            At::Literal(i) | At::Pattern(i) => Some(i),
            At::Computed => None,
        }
    }
}

impl<'a> Infer<'a> {
    /// The element at `at`, or why there is none. `proven` is an index the
    /// loop-shape analysis showed in range, or `--unchecked-index`.
    pub(super) fn element_type(&mut self, obj: &Ty, at: At, proven: bool) -> Result<Ty, String> {
        let maybe = |t: Ty| if proven { t } else { t.opt() };
        Ok(match indexable(obj) {
            Ty::Any => Ty::Any,
            Ty::Error => Ty::Error,
            Ty::Never => Ty::Never,
            // An out-of-range argument is undefined, which any already admits.
            Ty::Arguments => Ty::Any,
            Ty::Tuple(ts) => match at {
                At::Literal(i) | At::Pattern(i) if i < ts.len() => ts[i].clone(),
                At::Pattern(_) => Ty::Undef,
                At::Literal(_) => return Err("a tuple index must be a literal in range".into()),
                // `[]` has no position to read, so every read is `undefined`.
                At::Computed if ts.is_empty() => Ty::Undef,
                At::Computed => match self.join_types(ts.iter().cloned().collect()) {
                    Some(t) => maybe(t),
                    None => {
                        return Err("the positions of this tuple have no one type a computed index can read".into());
                    }
                },
            },
            // `[A, A, ...A[]]`: the positions under the minimum are there.
            Ty::ArrayMin(array, least) => {
                let Ty::Array(e) = &**array else { return Err(format!("`{}` has no elements", self.a.show(obj))) };
                match at.position() {
                    Some(i) if i < *least => (**e).clone(),
                    _ => maybe((**e).clone()),
                }
            }
            // `[T0, T1, ...U[]]`: fixed head positions keep their own types,
            // trailing positions take `U` (optional past `min_len`), and
            // computed indices read the joined array element type.
            Ty::OpenTuple(o) => {
                let Ty::Array(joined) = o.array.inner() else {
                    return Err(format!("`{}` has no elements", self.a.show(obj)));
                };
                match at {
                    At::Literal(i) | At::Pattern(i) if i < o.head.len() => o.head[i].clone(),
                    At::Literal(i) | At::Pattern(i) => {
                        if i < o.min_len { o.rest.clone() } else { maybe(o.rest.clone()) }
                    }
                    At::Computed => maybe((**joined).clone()),
                }
            }
            // A group that did not take part is missing; the whole match,
            // `RegExpExecArray`'s `0: string`, is always there.
            Ty::MatchResult => match at.position() {
                Some(0) => Ty::Str,
                _ => Ty::Str.opt(),
            },
            Ty::TemplateStrings => match at {
                At::Pattern(_) => Ty::Str.opt(),
                _ => maybe(Ty::Str),
            },
            Ty::Array(e) => match at {
                At::Pattern(_) => (**e).clone().opt(),
                _ => maybe((**e).clone()),
            },
            Ty::Gen(e, ..) | Ty::Iter(e) if matches!(at, At::Pattern(_)) => (**e).clone().opt(),
            // A typed array's element is a `number` at every width but the
            // `BigInt64Array` pair, whose values are not numbers at any size.
            Ty::TypedArray(p) => maybe(p.elem_ty()),
            // `s[i]` is the character there, or nothing.
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => match at {
                At::Pattern(_) => Ty::Str.opt(),
                _ => maybe(Ty::Str),
            },
            // A union of tuples and arrays, the router's two result shapes:
            // what each member holds there, joined, which the builder reads
            // by switching on the member.
            held @ (Ty::Sum(_) | Ty::Union(_))
                if let Some(members) = self.union_members_of(held)
                    && crate::ty::sequence_union(&members) =>
            {
                let held = held.clone();
                let mut parts = UnionParts::default();
                let mut each = Vec::new();
                for member in &members {
                    let t = self.element_type(member, at, proven)?;
                    self.collect_member(t.clone(), &mut parts);
                    each.push(t);
                }
                let out = self.assemble_union(oxc_span::Span::default(), parts);
                for t in &each {
                    self.compatible(t, &out);
                }
                if let Some(i) = at.position() {
                    self.a.sequence_elements.insert((held, i), out.clone());
                }
                out
            }
            other => return Err(format!("cannot destructure a `{}` as an array", self.a.show(other))),
        })
    }

    /// What a rest element after `from` named positions binds.
    pub(super) fn element_rest(&mut self, obj: &Ty, from: usize) -> Result<Ty, String> {
        Ok(match indexable(obj) {
            Ty::Any => Ty::Array(Arc::new(Ty::Any)),
            Ty::Error => Ty::Error,
            Ty::Never => Ty::Array(Arc::new(Ty::Never)),
            Ty::Array(e) | Ty::Gen(e, ..) | Ty::Iter(e) => Ty::Array(Arc::clone(e)),
            Ty::ArrayMin(array, _) => (**array).clone(),
            Ty::OpenTuple(o) => {
                if from >= o.head.len() {
                    Ty::Array(Arc::new(o.rest.clone()))
                } else {
                    o.array.clone()
                }
            }
            Ty::MatchResult => Ty::Array(Arc::new(Ty::Str.opt())),
            Ty::TemplateStrings => Ty::Array(Arc::new(Ty::Str)),
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Ty::Array(Arc::new(Ty::Str)),
            // The elements it did not name, which is a tuple of its own and
            // has somewhere to put each type.
            Ty::Tuple(items) => {
                let at = from.min(items.len());
                Ty::Tuple(items.slice(at..items.len()))
            }
            other => return Err(format!("a rest element of `{}` is not supported", self.a.show(other))),
        })
    }
}

/// The value a read indexes: past an absence, which the caller has reported
/// or proved away, and past an indexed access to what it names, but not past
/// the length a `[A, ...A[]]` guarantees, which is the point of asking here.
fn indexable(t: &Ty) -> &Ty {
    match t {
        Ty::Opt(inner, _) => indexable(inner),
        Ty::Indexed { object, .. } => indexable(object),
        other => other,
    }
}
