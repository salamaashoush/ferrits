//! Each case is a program and what `tsc` prints for the type of each name it
//! declares at its top level, taken from `tsc` itself.

use oxc_allocator::Allocator;
use oxc_ast::ast::*;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;

use crate::{Checker, SourceFile};

/// The type of every top-level `const`, `let`, `var` and function, as
/// `name: type`, in order.
fn types_of(src: &str) -> Vec<String> {
    let alloc: &'static Allocator = Box::leak(Box::default());
    let mut files = Vec::new();
    for (name, text) in crate::libs::closure("es2024") {
        let program = Parser::new(alloc, text, SourceType::d_ts()).parse().program;
        let program: &'static Program<'static> = alloc.alloc(program);
        let semantic = Box::leak(Box::new(SemanticBuilder::new().with_build_nodes(true).build(program).semantic));
        files.push(SourceFile { name: format!("lib.{name}.d.ts"), program, semantic, node_base: 0, force_module: false });
    }
    let text: &'static str = alloc.alloc_str(src);
    let program = Parser::new(alloc, text, SourceType::ts()).parse().program;
    let program: &'static Program<'static> = alloc.alloc(program);
    let semantic = Box::leak(Box::new(SemanticBuilder::new().with_build_nodes(true).build(program).semantic));
    files.push(SourceFile { name: "main.ts".into(), program, semantic, node_base: 0, force_module: false });
    let me = (files.len() - 1) as u32;
    let mut c = Checker::new(files);
    let mut out = Vec::new();
    for stmt in &program.body {
        let ids: Vec<&BindingIdentifier<'_>> = match stmt {
            Statement::VariableDeclaration(v) => v.declarations.iter().flat_map(|d| d.id.get_binding_identifiers()).collect(),
            Statement::FunctionDeclaration(f) => f.id.iter().collect(),
            _ => continue,
        };
        for id in ids {
            let s = c.binding_symbol(me, id).expect("a declared name has a symbol");
            let t = c.get_type_of_symbol(s);
            out.push(format!("{}: {}", id.name, c.type_to_string(t)));
        }
    }
    out
}

fn check(src: &str, want: &[&str]) {
    let got = types_of(src);
    assert_eq!(got, want, "\nsource:\n{src}");
}

#[test]
fn primitives_and_literals() {
    check(
        "declare const a: string; declare const b: number | undefined; const c = 1; let d = 1; const e = \"x\"; let f = true; declare const g: 1 | 2 | \"z\";",
        &["a: string", "b: number | undefined", "c: 1", "d: number", "e: \"x\"", "f: boolean", "g: \"z\" | 1 | 2"],
    );
}

#[test]
fn unions_order_and_boolean() {
    check(
        "declare const a: undefined | string | null | number; declare const b: true | false | string; declare const c: boolean | undefined;",
        &["a: string | number | null | undefined", "b: string | boolean", "c: boolean | undefined"],
    );
}

#[test]
fn arrays_and_tuples() {
    check(
        "declare const a: string[]; declare const b: Array<number | string>; declare const c: [number, string?]; declare const d: readonly string[]; declare const e: [a: number, ...rest: string[]]; const f = [1, 2];",
        &[
            "a: string[]",
            "b: (string | number)[]",
            "c: [number, string?]",
            "d: readonly string[]",
            "e: [a: number, ...rest: string[]]",
            "f: number[]",
        ],
    );
}

#[test]
fn object_and_function_types() {
    check(
        "declare const a: { x: number; y?: string }; declare const b: (x: number, y?: string) => void; declare const c: {}; function f(a: number, b = \"s\"): string { return \"\"; }",
        &["a: { x: number; y?: string; }", "b: (x: number, y?: string) => void", "c: {}", "f: (a: number, b?: string) => string"],
    );
}

#[test]
fn interfaces_aliases_and_generics() {
    check(
        "interface Box<T> { value: T } type Pair<A, B> = [A, B]; type Opt<T> = T | undefined; declare const a: Box<string>; declare const b: Pair<number, string>; declare const c: Opt<number>; declare const d: Map<string, number>; declare const e: Promise<void>;",
        &["a: Box<string>", "b: Pair<number, string>", "c: Opt<number>", "d: Map<string, number>", "e: Promise<void>"],
    );
}

#[test]
fn indexed_access_and_keyof() {
    check(
        "interface P { a: string; b: number } declare const a: P[\"a\"]; declare const b: keyof P; declare const c: P[keyof P];",
        &["a: string", "b: keyof P", "c: string | number"],
    );
}

#[test]
fn lib_globals() {
    let alloc: &'static Allocator = Box::leak(Box::default());
    let mut files = Vec::new();
    for (name, text) in crate::libs::closure("es2024") {
        let program = Parser::new(alloc, text, SourceType::d_ts()).parse().program;
        let program: &'static Program<'static> = alloc.alloc(program);
        let semantic = Box::leak(Box::new(SemanticBuilder::new().with_build_nodes(true).build(program).semantic));
        files.push(SourceFile { name: format!("lib.{name}.d.ts"), program, semantic, node_base: 0, force_module: false });
    }
    let n = files.len();
    let c = Checker::new(files);
    let array = c.symbols.globals.get("Array").copied();
    assert!(n > 10, "{n} lib files");
    let a = array.expect("Array is a global");
    let s = c.symbols.get(a);
    assert!(s.flags.intersects(crate::SymbolFlags::INTERFACE), "{:?} with {} declarations", s.flags, s.declarations.len());
}

#[test]
fn type_argument_inference() {
    check(
        "declare function id<T>(x: T): T; const a = id(1); let b = id(1);\
         declare const s: symbol; const ws = new WeakSet([s]);\
         const m = [1, 2].map(x => String(x));\
         declare function f<T, U>(a: T[], g: (x: T) => U): U[]; const r = f([1], x => x + 1);\
         declare function pair<T>(a: T, b: T): T; const p = pair(1, \"x\");",
        &[
            "id: <T>(x: T) => T",
            "a: 1",
            "b: number",
            "s: symbol",
            "ws: WeakSet<symbol>",
            "m: string[]",
            "f: <T, U>(a: T[], g: (x: T) => U) => U[]",
            "r: number[]",
            "pair: <T>(a: T, b: T) => T",
            "p: 1",
        ],
    );
}

/// The type of each bare `x;` statement, in source order: what flow
/// analysis makes of `x` at that point.
fn flow_types_of(src: &str) -> Vec<String> {
    flow_types_and_errors_of(src).0
}

/// `flow_types_of`, and each error reported on the way as the text it is
/// reported at and its message.
fn flow_types_and_errors_of(src: &str) -> (Vec<String>, Vec<(String, String)>) {
    let alloc: &'static Allocator = Box::leak(Box::default());
    let mut files = Vec::new();
    for (name, text) in crate::libs::closure("es2024") {
        let program = Parser::new(alloc, text, SourceType::d_ts()).parse().program;
        let program: &'static Program<'static> = alloc.alloc(program);
        let semantic = Box::leak(Box::new(SemanticBuilder::new().with_build_nodes(true).build(program).semantic));
        files.push(SourceFile { name: format!("lib.{name}.d.ts"), program, semantic, node_base: 0, force_module: false });
    }
    let text: &'static str = alloc.alloc_str(src);
    let program = Parser::new(alloc, text, SourceType::ts()).parse().program;
    let program: &'static Program<'static> = alloc.alloc(program);
    let semantic: &'static oxc_semantic::Semantic<'static> = Box::leak(Box::new(SemanticBuilder::new().with_build_nodes(true).build(program).semantic));
    files.push(SourceFile { name: "main.ts".into(), program, semantic, node_base: 0, force_module: false });
    let me = (files.len() - 1) as u32;
    let mut c = Checker::new(files);
    let mut out = Vec::new();
    for node in semantic.nodes().iter() {
        if let oxc_ast::AstKind::ExpressionStatement(s) = node.kind()
            && let Expression::Identifier(id) = &s.expression
        {
            let t = c.type_at_node(me, id.node_id()).expect("a checked reference has a type");
            out.push(c.type_to_string(t));
        }
    }
    let errors = c.diagnostics.iter().filter(|d| d.file == me).map(|d| (text[d.start as usize..d.end as usize].to_string(), d.message.clone())).collect();
    (out, errors)
}

fn check_flow(src: &str, want: &[&str]) {
    let got = flow_types_of(src);
    assert_eq!(got, want, "\nsource:\n{src}");
}

#[test]
fn narrowing_by_typeof_truthiness_and_equality() {
    check_flow(
        "declare const a: string | number; if (typeof a === \"string\") { a; } else { a; } a;",
        &["string", "number", "string | number"],
    );
    check_flow("declare const b: string | undefined; if (b) { b; } else { b; } if (b !== undefined) { b; }", &["string", "string | undefined", "string"]);
    check_flow("declare const c: \"x\" | \"y\" | 1; if (c === \"x\") { c; } else { c; }", &["\"x\"", "\"y\" | 1"]);
}

#[test]
fn assignments_and_loops() {
    check_flow("let x: string | number = 1; x; x = \"a\"; x;", &["number", "string"]);
    check_flow("let y: string | number = 1; while (Math.random()) { y; y = \"s\"; } y;", &["string | number", "string | number"]);
    check_flow("let z; z = 1; z; z = \"s\"; z;", &["number", "string"]);
}

#[test]
fn evolving_arrays_and_discriminants() {
    check_flow("const d = []; d.push(1); d.push(\"s\"); d;", &["(string | number)[]"]);
    check_flow(
        "type S = { kind: \"a\"; a: number } | { kind: \"b\"; b: string }; declare const s: S; if (s.kind === \"a\") { s; } else { s; }",
        &["{ kind: \"a\"; a: number; }", "{ kind: \"b\"; b: string; }"],
    );
    check_flow("declare const e: Date | string; if (e instanceof Date) { e; } else { e; }", &["Date", "string"]);
    check_flow("function isS(v: unknown): v is string { return typeof v === \"string\"; } declare const g: string | number; if (isS(g)) { g; } else { g; }", &["string", "number"]);
}

#[test]
fn an_array_alias_names_itself() {
    check_flow(
        "type Nest = (number | Nest)[]; declare const nest: Nest; nest; const first = nest[0]; first;\
         for (const item of nest) { item; if (typeof item === \"number\") { item; } else { item; } }",
        &["Nest", "number | Nest", "number | Nest", "number", "Nest"],
    );
    check_flow(
        "type R = readonly (string | R)[]; declare const r: R; r; const r0 = r[0]; r0;\
         type L<T> = T | L<T>[]; declare const l: L<number>; l; if (typeof l !== \"number\") { l; const e = l[0]; e; }",
        &["R", "string | R", "L<number>", "L<number>[]", "L<number>"],
    );
}

#[test]
fn a_tuple_alias_names_itself() {
    check_flow(
        "type Pair = [string, Pair?]; declare const pair: Pair; pair; const rest = pair[1]; rest; const [head, tail] = pair; head; tail;\
         type Named = [name: string, ...rest: Named[]]; declare const named: Named; named; const n1 = named[1]; n1;",
        &["Pair", "Pair | undefined", "string", "Pair | undefined", "Named", "Named"],
    );
}

#[test]
fn aliases_name_each_other() {
    check_flow(
        "type A = (number | B)[]; type B = { [k: string]: A | B }; declare const ab: A | B; ab;\
         if (Array.isArray(ab)) { ab; for (const item of ab) { item; } } else { ab; const v = ab[\"k\"]; v; }",
        &["A | B", "A", "number | B", "B", "A | B"],
    );
}

#[test]
fn a_generic_reference_names_the_alias_it_is_in() {
    check_flow("type M = Map<string, M>; declare const m: M; m; const inner = m.get(\"k\"); inner;", &["M", "M | undefined"]);
    check_flow(
        "function local<T>(x: T) { type Tree = (T | Tree)[]; const t: Tree = [x, [x, [x]]]; t; const t0 = t[0]; t0; return t; }\
         const made = local(\"s\"); made; const m0 = made[0]; m0;",
        &["Tree", "T | Tree", "Tree", "string | Tree"],
    );
    // `B` does not name `T`, and what it holds does.
    check_flow(
        "function local<T>(x: T) { type A = (T | A)[]; type B = A[]; const b: B = [[x]]; return b; }\
         const made = local(\"s\"); made; const m0 = made[0]; m0; const m00 = m0[0]; m00;",
        &["B", "A", "string | A"],
    );
}

#[test]
fn which_aliases_name_a_reference() {
    check_flow(
        "type Wrap<T> = T[]; type Twice<T> = Wrap<Wrap<T>>; declare const w: Twice<number>; w; const w0 = w[0]; w0;\
         type Loose = []; declare const e: Loose; e;\
         type Spread<T extends unknown[]> = [...T, number]; declare const sp: Spread<[string]>; sp;\
         type Plain = Map<string, number>; declare const plain: Plain; plain;",
        &["Twice<number>", "Wrap<number>", "[]", "[string, number]", "Plain"],
    );
}

/// Types that hold nothing but themselves, related, spread, mapped and
/// iterated: each walk over one has to end.
#[test]
fn references_that_hold_only_themselves() {
    check_flow(
        "type T0 = T0[]; type T1 = [T1]; type T2 = T2[] | string; type T3 = Array<T3>; type T4 = Promise<T4>;\
         type T5 = [T5?]; type T6 = readonly T6[]; type T8 = Map<T8, T8>;\
         declare let a0: T0; declare let a1: T1; declare let a2: T2; declare let a3: T3; declare let a5: T5; declare let a6: T6; declare let a8: T8;\
         a0 = a3; a3 = a0;\
         const b0 = a0[0]; b0; const b1 = a1[0]; b1; const c1 = [...a1]; c1; const b3 = a3.map(x => x); b3;\
         const b5 = a5[0]; b5; const b6 = a6.concat(a6); b6; const b8 = a8.get(a8); b8; const s0 = [...a0, ...a3]; s0;\
         for (const e of a0) { e; }\
         if (typeof a2 !== \"string\") { a2; const [first] = a2; first; }\
         async function f(p: T4) { const x = await p; x; }\
         const eq = a0 === a3; eq; const lit: T0 = [[], [[]]]; lit; const pairs: T1[] = [a1, [a1]]; pairs;",
        &["T0", "T1", "T1[]", "T3[]", "T5 | undefined", "T6[]", "T8 | undefined", "T0[]", "T0", "T2[]", "T2", "any", "boolean", "T0", "T1[]"],
    );
}

#[test]
fn type_arguments_that_need_themselves_are_reported() {
    let (types, errors) = flow_types_and_errors_of(
        "type Mxs = Mx<'list', Mxs['p1']>; interface Mx<T, K> { p1: T; p2: K; }\
         type ArrElem = ['list', ArrElem[number][0]][]; type TupleElem = [['list', TupleElem[0][0]]];\
         declare const m: Mxs; const p1 = m.p1; p1; declare const a: ArrElem; const a0 = a[0]; a0; declare const t: TupleElem; const t0 = t[0]; t0;",
    );
    assert_eq!(types, ["any", "[any, any]", "[any, any]"]);
    let want = [
        ("Mx<'list', Mxs['p1']>", "Type arguments for 'Mx' circularly reference themselves."),
        ("['list', ArrElem[number][0]]", "Tuple type arguments circularly reference themselves."),
        ("['list', TupleElem[0][0]]", "Tuple type arguments circularly reference themselves."),
    ];
    let got: Vec<(&str, &str)> = errors.iter().map(|(at, message)| (at.as_str(), message.as_str())).collect();
    assert_eq!(got, want);
}

#[test]
fn conditional_mapped_and_template_types() {
    check(
        "type IsStr<T> = T extends string ? \"y\" : \"n\"; declare const a: IsStr<\"x\">; declare const b: IsStr<1 | \"x\">;\
         type Elem<T> = T extends (infer U)[] ? U : never; declare const c: Elem<number[]>;\
         declare const d: Partial<{ a: string; b: number }>; declare const e: Record<\"k\", number>;\
         declare const g: Pick<{ a: string; b: number }, \"a\">; declare const h: `id-${1 | 2}`; declare const i: Uppercase<\"ab\">;\
         declare const j: ReturnType<() => boolean>; declare const k: Awaited<Promise<number>>;",
        &[
            "a: \"y\"",
            "b: \"n\" | \"y\"",
            "c: number",
            "d: Partial<{ a: string; b: number; }>",
            "e: Record<\"k\", number>",
            "g: Pick<{ a: string; b: number; }, \"a\">",
            "h: \"id-1\" | \"id-2\"",
            "i: \"AB\"",
            "j: boolean",
            "k: number",
        ],
    );
}

#[test]
fn template_literal_infer() {
    check(
        "type H<K extends string> = K extends `${infer A}.${infer B}` ? [A, B] : never; declare const h: H<\"x.y\">; declare const r: Record<\"c\", number>; type N<K extends string, V> = K extends `${infer K0}.${infer KR}` ? { [P in K0]: N<KR, V> } : Record<K, V>; declare const n: N<\"x.y\", number>;",
        &["h: [\"x\", \"y\"]", "r: Record<\"c\", number>", "n: { x: Record<\"y\", number>; }"],
    );
}

#[test]
fn infer_in_template_literal_has_string_constraint() {
    check(
        "type N<K extends string, V> = K extends `${infer K0}.${infer KR}` ? { [P in K0]: N<KR, V> } : Record<K, V>; declare const a: N<\"y\", number>; type M<K extends string, V> = K extends `${infer K0}.${infer KR}` ? [KR, Record<KR, V>] : never; declare const b: M<\"x.y\", number>;",
        &["a: Record<\"y\", number>", "b: [\"y\", Record<\"y\", number>]"],
    );
}
