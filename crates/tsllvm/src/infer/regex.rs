//! What a pattern can be asked, and what a string can be asked with one.
//!
//! Separate from the table because neither is a member with a signature: a
//! pattern's `test` lowers to the matcher emitted for that pattern, and
//! `replace` means one thing given a string and another given a pattern.

use std::sync::Arc;
use super::*;

/// How many arguments a replacement function over a pattern built at run time
/// may take, the match included: `ts_re_replace_dyn_fn` calls it through a
/// switch of this many arms.
pub(crate) const REPLACER_PARAMS: usize = 8;

impl<'a> Infer<'a> {
    /// A method on a pattern, or a string method whose first argument is one.
    pub(super) fn tc_regex_call(
        &mut self,
        recv: &Ty,
        prop: &str,
        c: &'a CallExpression<'a>,
        span: Span,
    ) -> Option<Ty> {
        if *recv == Ty::Regex {
            let subject = |me: &mut Self| {
                if let Some(e) = c.arguments.first().and_then(|a| a.as_expression()) {
                    let t = me.tc_expr(e, Some(&Ty::Str));
                    me.check_assign(e.span(), &t, &Ty::Str);
                }
            };
            return Some(match prop {
                "test" => {
                    subject(self);
                    Ty::Bool
                }
                // What node answers is an array carrying `index`, `input` and
                // `groups` as properties, and an array with properties on it
                // is not a type this compiler has. Answering the plain array
                // would print differently, which is the one thing that is not
                // allowed, so it says so instead.
                "exec" => {
                    subject(self);
                    // `null` rather than `undefined` when nothing matched,
                    // which is what a program tests for.
                    Ty::MatchResult.opt_with(Nullish::NULL)
                }
                other => {
                    self.err(span, format!("`RegExp` has no method `{}` here", other));
                    Ty::Error
                }
            });
        }
        if *recv.inner() != Ty::Str {
            return None;
        }
        // Only when the first argument is a pattern: everything else is the
        // string member the table declares.
        let first = c.arguments.first().and_then(|a| a.as_expression())?;
        if !matches!(prop, "replace" | "replaceAll" | "split" | "match" | "matchAll" | "search") {
            return None;
        }
        let at = self.tc_expr(first, None);
        if at != Ty::Regex && *at.inner() != Ty::RegExp {
            // `split` and `match` over a string are the table's, and so is a
            // `replace` whose pattern is a plain string.
            return None;
        }
        // A pattern that arrived as a string has no group count and no flags
        // until it is built. A replacement function is typed from the group
        // count, so that one says so; the rest answer one type either way.
        // An object over a pattern written down has the pattern's group count
        // and flags, so it is asked what the pattern itself would be. A
        // sticky one is the exception: where it matches is its `lastIndex`.
        let known = self
            .known_pattern(first)
            .is_some_and(|i| !self.a.regexes[i as usize].flags.sticky);
        if *at.inner() == Ty::RegExp && !known {
            return Some(match prop {
                "search" => Ty::Num,
                "split" => Ty::Array(Arc::new(Ty::Str)),
                "replace" | "replaceAll" => {
                    let Some(rep) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
                        self.err(span, format!("`{prop}` needs a replacement"));
                        return Some(Ty::Str);
                    };
                    // A function is handed the match and then `any`s, as
                    // `tsc` types them: which of them are groups, the offset
                    // or the subject is the pattern's group count, which only
                    // the run knows, so each arrives as what it turned out to
                    // be. How many it takes is what was written.
                    let written = match rep {
                        Expression::ArrowFunctionExpression(f) => Some((f.params.items.len(), f.params.rest.is_some())),
                        Expression::FunctionExpression(f) => Some((f.params.items.len(), f.params.rest.is_some())),
                        _ => None,
                    };
                    let rt = match written {
                        Some(_) => None,
                        None => Some(self.tc_expr(rep, Some(&Ty::Str))),
                    };
                    let taken = match (&written, rt.as_ref().map(Ty::inner)) {
                        (Some((n, rest)), _) => Some((*n, *rest)),
                        (None, Some(Ty::Fn(f))) => Some((f.params.len(), f.rest)),
                        _ => None,
                    };
                    match taken {
                        Some((_, true)) => self.err(
                            span,
                            "a replacement function over a pattern built at run time takes its \
                             arguments one by one; a rest parameter is not built",
                        ),
                        Some((n, false)) if n > REPLACER_PARAMS => self.err(
                            span,
                            format!("a replacement function over a pattern built at run time takes at most \
                                     {REPLACER_PARAMS} arguments"),
                        ),
                        Some((n, false)) => {
                            let mut params = vec![Ty::Str];
                            params.extend(std::iter::repeat_n(Ty::Any, n.saturating_sub(1)));
                            let want = Ty::Fn(Arc::new(crate::ty::FnTy::new(params, Ty::Str)));
                            let got = match rt {
                                Some(t) => t,
                                None => self.tc_expr(rep, Some(&want)),
                            };
                            self.check_assign(rep.span(), &got, &want);
                        }
                        None => self.check_assign(rep.span(), rt.as_ref().unwrap_or(&Ty::Str), &Ty::Str),
                    }
                    Ty::Str
                }
                "matchAll" => Ty::Iter(Arc::new(Ty::MatchResult)),
                // Every match under `g` and what `exec` answers without it,
                // which `tsc` types as one `RegExpMatchArray` whose `index`
                // and `input` may be absent; the runtime asks the flag.
                "match" => Ty::MatchResult.opt_with(Nullish::NULL),
                _ => unreachable!("the list above"),
            });
        }
        let global = self.known_pattern(first).is_some_and(|i| self.a.regexes[i as usize].flags.global);
        Some(match prop {
            "replace" | "replaceAll" => {
                let Some(rep) = c.arguments.get(1).and_then(|a| a.as_expression()) else {
                    self.err(span, format!("`{prop}` needs a replacement"));
                    return Some(Ty::Str);
                };
                // The replacement is a string or a function of the match and
                // its groups. The callback's parameters are typed from the
                // pattern, which is what makes `(_, c) => c.toUpperCase()`
                // compile without an annotation on `c`.
                let mut params = vec![Ty::Str];
                if let Some(i) = self.known_pattern(first) {
                    let re = &self.a.regexes[i as usize];
                    params.extend((1..=re.groups).map(|g| {
                        if re.optional.contains(&g) { Ty::Str.opt() } else { Ty::Str }
                    }));
                }
                // node hands the offset and the whole subject after the
                // groups, and a callback may take them.
                params.push(Ty::Num);
                params.push(Ty::Str);
                let hint = Ty::Fn(Arc::new(crate::ty::FnTy::new(params, Ty::Str)));
                let rt = self.tc_expr(rep, Some(&hint));
                if !matches!(rt.inner(), Ty::Fn(_)) {
                    self.check_assign(rep.span(), &rt, &Ty::Str);
                }
                if prop == "replaceAll" && !global {
                    self.err(
                        span,
                        "`replaceAll` needs a pattern with the `g` flag, which is what \
                         node throws for",
                    );
                }
                Ty::Str
            }
            "split" => Ty::Array(Arc::new(Ty::Str)),
            // With `g` it is every match, which is a plain array. Without, it
            // is what `exec` answers, and that carries properties an array
            // cannot have here.
            // Every element is a match, so none of them is missing. Typing
            // them `string | undefined` made `join` format each as an object,
            // the element kind being what the runtime joins by.
            "match" if global => Ty::Array(Arc::new(Ty::Str)).opt_with(Nullish::NULL),
            // Without `g` it is what `exec` answers.
            "match" => Ty::MatchResult.opt_with(Nullish::NULL),
            // Every match, as the results rather than the strings, which is
            // what makes a group readable per match.
            "matchAll" => Ty::Iter(Arc::new(Ty::MatchResult)),
            "search" => Ty::Num,
            _ => unreachable!("the list above"),
        })
    }

    /// Which pattern an expression is, where it is one written down.
    ///
    /// A literal is itself and a `const` bound to one is what it was bound to.
    /// The pattern and flags of a `new RegExp(...)` both of which are known
    /// here, as the text to parse.
    ///
    /// A string literal, or a pattern written down and handed to the
    /// constructor, which is what `new RegExp(/x/, "g")` is. Anything computed
    /// answers `None` and is parsed when it arrives instead.
    pub(super) fn static_pattern(
        &mut self,
        n: &'a NewExpression<'a>,
    ) -> Option<(String, String, Span)> {
        let first = n.arguments.first().and_then(|a| a.as_expression())?;
        let (src, span) = match first {
            Expression::StringLiteral(l) => (l.value.as_str().to_string(), l.span),
            Expression::RegExpLiteral(r) => {
                (r.regex.pattern.text.as_str().to_string(), r.span)
            }
            _ => return None,
        };
        let flags = match n.arguments.get(1).and_then(|a| a.as_expression()) {
            None => match first {
                // A pattern handed over whole keeps its own flags.
                Expression::RegExpLiteral(r) => r.regex.flags.to_string(),
                _ => String::new(),
            },
            Some(Expression::StringLiteral(l)) => l.value.as_str().to_string(),
            Some(_) => return None,
        };
        Some((src, flags, span))
    }

    /// Anything else is a pattern this compiler cannot compile, because there
    /// is nothing to compile until it runs.
    pub(super) fn regex_at(&self, e: &Expression<'a>) -> Option<u32> {
        if let Some(i) = self.a.regex_at.get(&e.node_id()) {
            return Some(*i);
        }
        let Expression::Identifier(id) = e else { return None };
        let sym = self.sym_of(id)?;
        self.a.regex_of.get(&sym).copied()
    }

    /// The pattern an expression is or holds, where it was written down: a
    /// pattern itself, or a `const` bound to an object over one.
    pub(super) fn known_pattern(&self, e: &Expression<'a>) -> Option<u32> {
        if let Some(i) = self.regex_at(e) {
            return Some(i);
        }
        let Expression::Identifier(id) = e else { return None };
        let sym = self.sym_of(id)?;
        self.a.regex_object_of.get(&sym).copied()
    }
}
