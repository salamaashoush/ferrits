//! Standard JSDoc type reading for JavaScript (`.js`/`.mjs`/`.cjs`) units.
//!
//! Runs right before `SemanticBuilder` in `loader.rs`, turning standard JSDoc
//! annotations (`@typedef` + `@property`, `@type`, `@param`, `@returns`, and
//! parenthesized `/** @type {T} */ (expr)` casts) into native TypeScript AST
//! nodes parsed by `oxc_parser`. Both `crates/checker` and `infer` then handle
//! them through the single TypeScript type pipeline with zero duplication.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use oxc_allocator::{Allocator, Box, TakeIn, Vec as ArenaVec};
use oxc_ast::{ast::*, builder::AstBuilder};
use oxc_ast_visit::{Visit, VisitMut, walk, walk_mut};
use oxc_parser::Parser;
use oxc_span::{SourceType, Span};

/// Apply standard JSDoc annotations found in `program.comments` onto `program`
/// when `program` is a JavaScript unit.
pub(super) fn apply<'a>(program: &mut Program<'a>, source: &'a str, alloc: &'a Allocator) {
    if !program.source_type.is_javascript() {
        return;
    }
    if !source.contains("@typedef")
        && !source.contains("@type")
        && !source.contains("@param")
        && !source.contains("@return")
    {
        return;
    }

    // Collect all `/** ... */` JSDoc block comments sorted by byte offset.
    let mut blocks: Vec<(Span, String)> = Vec::new();
    for c in &program.comments {
        if !c.is_block() {
            continue;
        }
        let raw = &source[c.span.start as usize..c.span.end as usize];
        // `oxc` comment spans may include or exclude `/*` / `*/`; handle both.
        let inner = raw
            .strip_prefix("/*")
            .and_then(|s| s.strip_suffix("*/"))
            .unwrap_or(raw);
        let Some(body) = inner.strip_prefix('*') else {
            continue;
        };
        // Skip empty `/**/` comments.
        if body.is_empty() {
            continue;
        }
        blocks.push((c.span, clean_jsdoc(body)));
    }
    if blocks.is_empty() {
        return;
    }
    blocks.sort_by_key(|(s, _)| s.start);

    // Build the set of type names valid to reference in this file.
    let mut allowed = builtin_type_names();
    collect_file_decls(program, &mut allowed);

    // Pass 1: extract all `@typedef` definitions so their names are in scope
    // for `@type`, `@param`, `@returns`, and recursive `@typedef` fields.
    let mut typedef_decls: Vec<(Span, String, String)> = Vec::new();
    for (span, body) in &blocks {
        if let Some((name, rhs)) = parse_typedef(body) {
            allowed.insert(name.clone());
            typedef_decls.push((*span, name, rhs));
        }
    }

    // Parse valid `@typedef` statements into `Statement::TSTypeAliasDeclaration`.
    let mut injected: Vec<Statement<'a>> = Vec::new();
    for (span, name, rhs) in typedef_decls {
        let stmt_src = format!("type {name} = {rhs};");
        if let Some(stmt) = parse_type_alias(alloc, &stmt_src, span, &allowed) {
            injected.push(stmt);
        }
    }

    // Pass 2: walk the AST attaching `@type`, `@param`, `@returns`, and
    // parenthesized `/** @type {T} */ (expr)` casts.
    let mut injector = Injector {
        alloc,
        ast: AstBuilder::new(alloc),
        source,
        blocks: &blocks,
        allowed: &allowed,
        used_comments: HashSet::default(),
    };
    injector.visit_program(program);

    // Prepend synthesized `@typedef` aliases to `program.body` so they are
    // visible in the file's type scope.
    if !injected.is_empty() {
        let mut new_body = ArenaVec::with_capacity_in(injected.len() + program.body.len(), &alloc);
        for stmt in injected {
            new_body.push(stmt);
        }
        for stmt in program.body.drain(..) {
            new_body.push(stmt);
        }
        program.body = new_body;
    }
}

struct Injector<'a, 'b> {
    alloc: &'a Allocator,
    ast: AstBuilder<'a>,
    source: &'a str,
    blocks: &'b [(Span, String)],
    allowed: &'b HashSet<String>,
    used_comments: HashSet<u32>,
}

impl<'a, 'b> Injector<'a, 'b> {
    /// Find the closest JSDoc comment strictly preceding `pos` with only
    /// whitespace (and optional `//` line comments for statement-level docs)
    /// between the comment end and `pos`.
    fn preceding_comment(&self, pos: u32, allow_line_comments: bool) -> Option<(Span, &'b str)> {
        let idx = self.blocks.partition_point(|(s, _)| s.end <= pos);
        if idx == 0 {
            return None;
        }
        let (span, body) = &self.blocks[idx - 1];
        if self.used_comments.contains(&span.start) {
            return None;
        }
        // Account for `oxc` comment spans that exclude trailing `*/`.
        let mut gap_start = span.end as usize;
        if self.source.get(gap_start..gap_start + 2) == Some("*/") {
            gap_start += 2;
        }
        let gap_end = pos as usize;
        if gap_start > gap_end || gap_end > self.source.len() {
            return None;
        }
        let gap = &self.source[gap_start..gap_end];
        if is_trivia(gap, allow_line_comments) {
            Some((*span, body.as_str()))
        } else {
            None
        }
    }

    fn apply_var_decl(&mut self, decl: &mut VariableDeclaration<'a>, anchor: u32) {
        if decl.declarations.len() != 1 {
            return;
        }
        let d = &mut decl.declarations[0];
        if d.type_annotation.is_some() {
            return;
        }
        let Some((cspan, body)) = self.preceding_comment(anchor, true) else {
            return;
        };
        let Some(ty_str) = extract_tag_type(body, "@type") else {
            return;
        };
        if let Some(ann) = parse_type_annotation(self.alloc, &ty_str, cspan, self.allowed) {
            d.type_annotation = Some(ann);
            self.used_comments.insert(cspan.start);
        }
    }

    fn apply_function(&mut self, func: &mut Function<'a>, anchor: u32) {
        let Some((cspan, body)) = self.preceding_comment(anchor, true) else {
            return;
        };
        let params = extract_params(body);
        let ret = extract_tag_type(body, "@returns").or_else(|| extract_tag_type(body, "@return"));
        if params.is_empty() && ret.is_none() {
            return;
        }
        let mut applied = false;
        if !params.is_empty() {
            let map: HashMap<&str, (&str, bool)> = params
                .iter()
                .map(|(name, ty, opt)| (name.as_str(), (ty.as_str(), *opt)))
                .collect();
            for item in &mut func.params.items {
                let BindingPattern::BindingIdentifier(id) = &item.pattern else {
                    continue;
                };
                let name = id.name.as_str();
                let Some(&(ty_str, optional)) = map.get(name) else { continue };
                if item.type_annotation.is_some() {
                    continue;
                }
                if let Some(ann) = parse_type_annotation(self.alloc, ty_str, cspan, self.allowed) {
                    item.type_annotation = Some(ann);
                    if optional && item.initializer.is_none() {
                        item.optional = true;
                    }
                    applied = true;
                }
            }
        }
        if func.return_type.is_none()
            && let Some(ret_str) = ret
            && let Some(ann) = parse_type_annotation(self.alloc, &ret_str, cspan, self.allowed)
        {
            func.return_type = Some(ann);
            applied = true;
        }
        if applied {
            self.used_comments.insert(cspan.start);
        }
    }
}

impl<'a, 'b> VisitMut<'a> for Injector<'a, 'b> {
    fn visit_statement(&mut self, stmt: &mut Statement<'a>) {
        match stmt {
            Statement::VariableDeclaration(v) => {
                let start = v.span.start;
                self.apply_var_decl(v, start);
            }
            Statement::FunctionDeclaration(f) => {
                let start = f.span.start;
                self.apply_function(f, start);
            }
            Statement::ExportDeclaration(e) => {
                let start = e.span.start;
                match &mut e.declaration {
                    Declaration::VariableDeclaration(v) => self.apply_var_decl(v, start),
                    Declaration::FunctionDeclaration(f) => self.apply_function(f, start),
                    _ => {}
                }
            }
            Statement::ExportDefaultDeclaration(e) => {
                let start = e.span.start;
                if let ExportDefaultDeclarationKind::FunctionDeclaration(f) = &mut e.declaration {
                    self.apply_function(f, start);
                }
            }
            _ => {}
        }
        walk_mut::walk_statement(self, stmt);
    }

    fn visit_expression(&mut self, expr: &mut Expression<'a>) {
        // Walk children first so nested casts `/** @type {A} */ (/** @type {B} */ (x))`
        // convert inner-to-outer cleanly.
        walk_mut::walk_expression(self, expr);
        if let Expression::ParenthesizedExpression(p) = expr {
            let start = p.span.start;
            if let Some((cspan, body)) = self.preceding_comment(start, false)
                && let Some(ty_str) = extract_tag_type(body, "@type")
                && let Some(ts_type) = parse_ts_type(self.alloc, &ty_str, self.allowed)
            {
                let inner = p.expression.take_in(&self.ast);
                let span = p.span;
                *expr = Expression::TSAsExpression(TSAsExpression::boxed(
                    span, inner, ts_type, &self.ast,
                ));
                self.used_comments.insert(cspan.start);
            }
        }
    }
}

fn is_trivia(gap: &str, allow_line_comments: bool) -> bool {
    let bytes = gap.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if allow_line_comments && b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            i += 2;
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        return false;
    }
    true
}

/// Strip leading `*` prefixes from each line of a JSDoc comment body.
fn clean_jsdoc(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    for line in body.lines() {
        let trimmed = line.trim();
        let cleaned = trimmed.strip_prefix('*').map_or(trimmed, str::trim_start);
        out.push_str(cleaned);
        out.push('\n');
    }
    out
}

/// Extract a balanced `{...}` type expression starting at `rest` (which must
/// begin with `{` after trimming leading horizontal whitespace). Returns the
/// normalized TypeScript type string and the remainder after `}`.
fn take_braced_type(rest: &str) -> Option<(String, &str)> {
    let s = rest.trim_start_matches([' ', '\t']);
    if !s.starts_with('{') {
        return None;
    }
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    let raw = s[1..i].trim();
                    if raw.is_empty() {
                        return None;
                    }
                    return Some((normalize_jsdoc_type(raw), &s[i + 1..]));
                }
            }
            _ => {}
        }
    }
    None
}

/// Normalize standard JSDoc/Closure type shorthands to TypeScript syntax.
fn normalize_jsdoc_type(raw: &str) -> String {
    let mut s = raw.trim().replace(".<", "<");
    if s == "*" {
        return "any".to_string();
    }
    if let Some(inner) = s.strip_prefix("...") {
        s = format!("({})[]", normalize_jsdoc_type(inner));
    }
    if let Some(inner) = s.strip_suffix('=') {
        s = format!("({}) | undefined", normalize_jsdoc_type(inner));
    }
    if let Some(inner) = s.strip_prefix('!') {
        s = normalize_jsdoc_type(inner);
    } else if let Some(inner) = s.strip_prefix('?') {
        s = format!("({}) | null", normalize_jsdoc_type(inner));
    }
    s
}

/// Find the first tag `@name {Type}` in a cleaned JSDoc body.
fn extract_tag_type(body: &str, tag: &str) -> Option<String> {
    let mut search = body;
    while let Some(pos) = search.find(tag) {
        let after = &search[pos + tag.len()..];
        let boundary = pos == 0 || !search.as_bytes()[pos - 1].is_ascii_alphanumeric();
        let after_ok = after.is_empty() || after.starts_with([' ', '\t', '{']);
        if boundary && after_ok
            && let Some((ty, _)) = take_braced_type(after)
        {
            return Some(ty);
        }
        search = after;
    }
    None
}

/// Extract `@param {Type} name` / `@param {Type} [name]` / `@param {Type} [name=default]`.
fn extract_params(body: &str) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    let mut search = body;
    while let Some(pos) = search.find("@param") {
        let after = &search[pos + 6..];
        let boundary = pos == 0 || !search.as_bytes()[pos - 1].is_ascii_alphanumeric();
        let after_ok = after.starts_with([' ', '\t', '{']);
        if boundary && after_ok
            && let Some((ty, rest)) = take_braced_type(after)
        {
            let rest = rest.trim_start_matches([' ', '\t']);
            let (name, optional) = if let Some(bracketed) = rest.strip_prefix('[') {
                if let Some(end) = bracketed.find(']') {
                    let inside = &bracketed[..end];
                    let ident = inside.split('=').next().unwrap_or("").trim();
                    (ident, true)
                } else {
                    ("", false)
                }
            } else {
                let ident = rest
                    .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '$')
                    .next()
                    .unwrap_or("");
                (ident, false)
            };
            if is_valid_ident(name) {
                out.push((name.to_string(), ty, optional));
            }
        }
        search = after;
    }
    out
}

/// Extract `@typedef {object} Name` + `@property {T} field` (or `@typedef {T} Name`).
fn parse_typedef(body: &str) -> Option<(String, String)> {
    let pos = body.find("@typedef")?;
    let after = &body[pos + 8..];
    let (base_ty, rest) = take_braced_type(after)?;
    let name = rest
        .trim_start_matches([' ', '\t'])
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '$')
        .next()
        .unwrap_or("");
    if !is_valid_ident(name) {
        return None;
    }
    if base_ty.eq_ignore_ascii_case("object") {
        let mut fields = Vec::new();
        let mut search = body;
        while let Some(ppos) = search.find("@property").or_else(|| search.find("@prop ")) {
            let tag_len = if search[ppos..].starts_with("@property") { 9 } else { 5 };
            let pafter = &search[ppos + tag_len..];
            if let Some((fty, prest)) = take_braced_type(pafter) {
                let prest = prest.trim_start_matches([' ', '\t']);
                let (fname, opt) = if let Some(b) = prest.strip_prefix('[') {
                    let inside = b.split(']').next().unwrap_or("");
                    (inside.split('=').next().unwrap_or("").trim(), true)
                } else {
                    let id = prest
                        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '$')
                        .next()
                        .unwrap_or("");
                    (id, false)
                };
                if is_valid_ident(fname) {
                    if opt {
                        fields.push(format!("{fname}?: {fty};"));
                    } else {
                        fields.push(format!("{fname}: {fty};"));
                    }
                }
            }
            search = pafter;
        }
        if fields.is_empty() {
            return None;
        }
        Some((name.to_string(), format!("{{ {} }}", fields.join(" "))))
    } else {
        Some((name.to_string(), base_ty))
    }
}

fn is_valid_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else { return false };
    (first.is_ascii_alphabetic() || first == '_' || first == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

fn parse_type_alias<'a>(
    alloc: &'a Allocator,
    stmt_src: &str,
    span: Span,
    allowed: &HashSet<String>,
) -> Option<Statement<'a>> {
    let src: &'a str = alloc.alloc_str(stmt_src);
    let parsed = Parser::new(alloc, src, SourceType::ts()).parse();
    if !parsed.diagnostics.is_empty() || parsed.program.body.len() != 1 {
        return None;
    }
    let mut stmt = parsed.program.body.into_iter().next()?;
    let Statement::TSTypeAliasDeclaration(alias) = &mut stmt else {
        return None;
    };
    if !type_refs_allowed(&alias.type_annotation, allowed) {
        return None;
    }
    alias.span = span;
    Some(stmt)
}

fn parse_ts_type<'a>(
    alloc: &'a Allocator,
    ty_str: &str,
    allowed: &HashSet<String>,
) -> Option<TSType<'a>> {
    let buf = format!("type __jsdoc = {ty_str};");
    let src: &'a str = alloc.alloc_str(&buf);
    let parsed = Parser::new(alloc, src, SourceType::ts()).parse();
    if !parsed.diagnostics.is_empty() || parsed.program.body.len() != 1 {
        return None;
    }
    let stmt = parsed.program.body.into_iter().next()?;
    let Statement::TSTypeAliasDeclaration(alias) = stmt else {
        return None;
    };
    let ts_type = alias.unbox().type_annotation;
    if !type_refs_allowed(&ts_type, allowed) {
        return None;
    }
    Some(ts_type)
}

fn parse_type_annotation<'a>(
    alloc: &'a Allocator,
    ty_str: &str,
    span: Span,
    allowed: &HashSet<String>,
) -> Option<Box<'a, TSTypeAnnotation<'a>>> {
    let ts_type = parse_ts_type(alloc, ty_str, allowed)?;
    let ast = AstBuilder::new(alloc);
    Some(TSTypeAnnotation::boxed(span, ts_type, &ast))
}

struct RefChecker<'b> {
    allowed: &'b HashSet<String>,
    ok: bool,
}

impl<'a, 'b> Visit<'a> for RefChecker<'b> {
    fn visit_ts_type_reference(&mut self, r: &TSTypeReference<'a>) {
        let root = match &r.type_name {
            TSTypeName::IdentifierReference(id) => Some(id.name.as_str()),
            TSTypeName::QualifiedName(q) => {
                let mut cur = &q.left;
                loop {
                    match cur {
                        TSTypeName::IdentifierReference(id) => break Some(id.name.as_str()),
                        TSTypeName::QualifiedName(inner) => cur = &inner.left,
                        TSTypeName::ThisExpression(_) => break None,
                    }
                }
            }
            TSTypeName::ThisExpression(_) => None,
        };
        if let Some(name) = root
            && !self.allowed.contains(name)
        {
            self.ok = false;
            return;
        }
        walk::walk_ts_type_reference(self, r);
    }
}

fn type_refs_allowed(t: &TSType<'_>, allowed: &HashSet<String>) -> bool {
    let mut checker = RefChecker { allowed, ok: true };
    checker.visit_ts_type(t);
    checker.ok
}

fn collect_file_decls(program: &Program<'_>, out: &mut HashSet<String>) {
    for stmt in &program.body {
        match stmt {
            Statement::ImportDeclaration(i) => {
                if let Some(specs) = &i.specifiers {
                    for s in specs {
                        match s {
                            ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                out.insert(s.local.name.to_string());
                            }
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                                out.insert(s.local.name.to_string());
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                                out.insert(s.local.name.to_string());
                            }
                        }
                    }
                }
            }
            Statement::ClassDeclaration(c) => {
                if let Some(id) = &c.id {
                    out.insert(id.name.to_string());
                }
            }
            Statement::FunctionDeclaration(f) => {
                if let Some(id) = &f.id {
                    out.insert(id.name.to_string());
                }
            }
            Statement::ExportDeclaration(e) => {
                if let Declaration::ClassDeclaration(c) = &e.declaration
                    && let Some(id) = &c.id
                {
                    out.insert(id.name.to_string());
                }
            }
            Statement::ExportDefaultDeclaration(e) => {
                if let ExportDefaultDeclarationKind::ClassDeclaration(c) = &e.declaration
                    && let Some(id) = &c.id
                {
                    out.insert(id.name.to_string());
                }
            }
            _ => {}
        }
    }
}

fn builtin_type_names() -> HashSet<String> {
    [
        "Array", "ReadonlyArray", "ArrayLike", "Set", "Map", "WeakSet", "WeakMap",
        "Promise", "PromiseLike", "Record", "Partial", "Required", "Readonly",
        "Pick", "Omit", "Exclude", "Extract", "NonNullable", "ReturnType",
        "Parameters", "InstanceType", "ConstructorParameters", "Awaited",
        "Int8Array", "Uint8Array", "Uint8ClampedArray", "Int16Array", "Uint16Array",
        "Int32Array", "Uint32Array", "Float32Array", "Float64Array",
        "BigInt64Array", "BigUint64Array", "ArrayBuffer", "SharedArrayBuffer",
        "DataView", "Date", "RegExp", "Error", "TypeError", "RangeError",
        "SyntaxError", "ReferenceError", "EvalError", "URIError", "Function",
        "Object", "Symbol", "URL", "URLSearchParams", "Buffer", "Iterable",
        "Iterator", "AsyncIterable", "AsyncIterator", "Generator", "AsyncGenerator",
        "PropertyKey", "TemplateStringsArray", "HTMLElement", "HTMLCanvasElement",
        "OffscreenCanvas", "ImageBitmap", "ImageData", "CanvasRenderingContext2D",
        "GPUDevice", "GPUTexture", "GPUBuffer", "GPUCanvasContext",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}
