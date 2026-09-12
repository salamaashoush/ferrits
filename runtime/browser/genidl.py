#!/usr/bin/env python3
"""The DOM binding, written from the standard's own WebIDL.

`runtime/vendor/raylib/genshim.py` is the same idea over `raylib.h`: one parse
writes every half, so a member, the helper behind it and the page's side of it
cannot disagree about arity. What this one parses is the WebIDL under
`runtime/browser/webidl/`, which is the Web platform's own interface
definitions, and what it writes is five halves:

    runtime/browser/dom.h            the imports, one per member
    runtime/dom_api.c                the C wrappers the table names
    crates/tsllvm/src/rt/dom.rs      what the compiler may call
    crates/tsllvm/src/api/dom.rs     what a program may call, and how it lowers
    runtime/browser/dom.js           the page's side of the imports
    lib/@tsllvm/dom/index.ts         the classes a program writes against

A member whose types this cannot spell is declared and refused by name rather
than left out, which is the project's rule and what makes the gap countable:
`Lower::Todo` in the table, and the reason in a comment above it.

    python3 runtime/browser/genidl.py
"""

import re
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
IDL = HERE / "webidl"

# The interfaces this binding covers, in the order they are written out. Each
# is a file under `webidl/`, and what it inherits from has to be here too or
# the class it generates has no base.
INTERFACES = [
    "EventTarget",
    "Event",
    "UIEvent",
    "MouseEvent",
    "KeyboardEvent",
    "InputEvent",
    "Node",
    "Document",
    "Element",
    "HTMLElement",
    "HTMLInputElement",
    "HTMLCanvasElement",
    "Window",
    "Location",
    "History",
    "NodeList",
    "HTMLCollection",
    "DOMTokenList",
    "DOMRect",
    "DOMRectReadOnly",
    "CSSStyleDeclaration",
    "Storage",
    "Performance",
]

# What a WebIDL type is here. A member whose type is not in this table is
# refused by name with the type as its reason.
SCALARS = {
    "boolean": ("Bool", "int32_t", "boolean", "number"),
    "byte": ("Num", "int32_t", "number", "number"),
    "octet": ("Num", "int32_t", "number", "number"),
    "short": ("Num", "int32_t", "number", "number"),
    "unsigned short": ("Num", "int32_t", "number", "number"),
    "long": ("Num", "int32_t", "number", "number"),
    "unsigned long": ("Num", "int32_t", "number", "number"),
    "long long": ("Num", "double", "number", "number"),
    "unsigned long long": ("Num", "double", "number", "number"),
    "float": ("Num", "double", "number", "number"),
    "unrestricted float": ("Num", "double", "number", "number"),
    "double": ("Num", "double", "number", "number"),
    "unrestricted double": ("Num", "double", "number", "number"),
    "DOMHighResTimeStamp": ("Num", "double", "number", "number"),
}

STRINGS = {"DOMString", "USVString", "ByteString", "CSSOMString"}

# A mixin an interface includes whose file is not vendored, with why it is
# not: an `includes` naming one not here and not in this list stops the
# generator, since a member dropped without a word is the one failure this
# project does not allow.
ABSENT_MIXINS = {
    "Animatable": "the Web Animations API, which has no file in the WebIDL this reads from",
    "FontFaceSource": "the CSS Font Loading API",
    "GlobalCrypto": "`crypto` is this runtime's own, `runtime/crypto.c`",
    "GlobalU2F": "a Mozilla extension",
    "OnErrorEventHandlerForNodes": "an `EventHandler`, which `addEventListener` is the spelling of",
    "OnErrorEventHandlerForWindow": "an `EventHandler`, which `addEventListener` is the spelling of",
    "PopoverInvokerElement": "the popover API",
    "XPathEvaluator": "XPath",
}

# Members this generator will not write whatever their types say, each with
# why. `innerHTML` is the one that is refused rather than unspellable: a
# string the page parses as markup is how a page is broken into, and the
# surface has `textContent` and `append` for what it is used for.
DENY = {
    ("Element", "innerHTML"): "a page parses this as markup, which is how one is broken into",
    ("Element", "outerHTML"): "a page parses this as markup, which is how one is broken into",
    ("Element", "insertAdjacentHTML"): "a page parses this as markup, which is how one is broken into",
    ("Document", "write"): "a document written into after loading replaces itself",
    ("Document", "writeln"): "a document written into after loading replaces itself",
    ("Window", "eval"): "a page evaluating source it was handed is how one is broken into",
}


class Member:
    def __init__(self, iface, kind, name, ret, params, why=None):
        self.iface = iface
        self.kind = kind          # "attr", "attr-set" or "op"
        self.name = name
        self.ret = ret            # a Type or None
        self.params = params      # [(name, Type)]
        self.why = why            # refused, and the sentence saying so

    @property
    def key(self):
        suffix = {"attr": "_get", "attr-set": "_set", "op": ""}[self.kind]
        return f"{self.iface}_{self.name}{suffix}"

    @property
    def fn(self):
        """The name in the table, which is the interface and the member in
        one camel word: `documentGetElementById`, `elementClassNameGet`."""
        head = self.iface[0].lower() + self.iface[1:]
        tail = self.name[0].upper() + self.name[1:]
        suffix = {"attr": "Get", "attr-set": "Set", "op": ""}[self.kind]
        return head + tail + suffix

    @property
    def helper(self):
        return "ts_dom_" + snake(self.key)


class Type:
    def __init__(self, idl, nullable):
        self.idl = idl
        self.nullable = nullable

    def kind(self, enums, interfaces):
        if self.idl in SCALARS:
            return "scalar"
        if self.idl in STRINGS or self.idl in enums:
            return "string"
        if self.idl in ("void", "undefined"):
            return "void"
        if self.idl in interfaces:
            return "object"
        return None


# A WebIDL argument may be named what JavaScript reserves: `createEvent` takes
# one called `interface`, which is a syntax error in a module. The name is the
# generator's own on every side of the boundary, so renaming it costs nothing
# a program can see.
RESERVED = {
    "arguments", "await", "break", "case", "catch", "class", "const", "continue", "debugger",
    "default", "delete", "do", "else", "enum", "eval", "export", "extends", "false", "finally",
    "for", "function", "if", "implements", "import", "in", "instanceof", "interface", "let",
    "new", "null", "package", "private", "protected", "public", "return", "static", "super",
    "switch", "this", "throw", "true", "try", "typeof", "var", "void", "while", "with", "yield",
}


def spell(name):
    return name + "_" if name in RESERVED else name


def snake(name):
    out = []
    for i, c in enumerate(name):
        if c == "_":
            out.append("_")
        elif c.isupper():
            if i and name[i - 1] != "_" and not (name[i - 1].isupper() and (i + 1 == len(name) or name[i + 1].isupper())):
                out.append("_")
            out.append(c.lower())
        else:
            out.append(c)
    return "".join(out).replace("__", "_")


# ---------------------------------------------------------------- the parse

ATTR = re.compile(r"^\s*(readonly\s+)?attribute\s+([A-Za-z0-9_ ]+?)(\?)?\s+([A-Za-z_][A-Za-z0-9_]*)\s*;")
# The argument list is taken whole rather than to the first `)`, because a
# union type is written in parentheses: `optional (ElementCreationOptions or
# DOMString) options` is what `createElement`'s second argument is.
OP = re.compile(r"^\s*([A-Za-z0-9_ ]+?)(\?)?\s+([A-Za-z_][A-Za-z0-9_]*)\s*\((.*)\)\s*;")
IFACE = re.compile(r"^\s*(?:partial\s+)?interface\s+(?:mixin\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*(?::\s*([A-Za-z_][A-Za-z0-9_]*))?\s*\{?\s*$")
INCLUDES = re.compile(r"^\s*([A-Za-z_][A-Za-z0-9_]*)\s+includes\s+([A-Za-z_][A-Za-z0-9_]*)\s*;")
ENUM = re.compile(r"^\s*enum\s+([A-Za-z_][A-Za-z0-9_]*)\s*\{")
EXTENDED = re.compile(r"^\s*\[[^\]]*\]\s*")


def strip_comments(text):
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    return "\n".join(l for l in text.splitlines() if not l.lstrip().startswith("//"))


class Idl:
    """Every interface, mixin and enum in the files handed over.

    The parse is deliberately shallow: WebIDL has a grammar and this reads
    the four shapes the Web platform's own files are written in, which is an
    interface, a partial interface, a mixin and an `includes`. Anything it
    does not recognise is a line it skips, and a member that goes missing is
    one the table does not carry rather than one it gets wrong.
    """

    def __init__(self):
        self.bodies = {}      # name -> [line]
        self.bases = {}       # name -> base
        self.includes = {}    # name -> [mixin]
        self.enums = set()

    def read(self, path):
        text = strip_comments(path.read_text())
        lines = text.splitlines()
        i = 0
        while i < len(lines):
            line = lines[i]
            m = ENUM.match(line)
            if m:
                self.enums.add(m.group(1))
                i += 1
                continue
            m = INCLUDES.match(line)
            if m:
                self.includes.setdefault(m.group(1), []).append(m.group(2))
                i += 1
                continue
            m = IFACE.match(line)
            if m:
                name, base = m.group(1), m.group(2)
                if base:
                    self.bases[name] = base
                body = []
                i += 1
                # The brace is on the header's line or on the next one, and
                # both spellings are in the platform's own files.
                if "{" not in line:
                    while i < len(lines) and "{" not in lines[i]:
                        i += 1
                    i += 1
                depth = 1
                while i < len(lines) and depth:
                    depth += lines[i].count("{") - lines[i].count("}")
                    if depth:
                        body.append(lines[i])
                    i += 1
                self.bodies.setdefault(name, []).extend(body)
                continue
            i += 1

    def members(self, iface, interfaces):
        """The members of one interface, its mixins included and its base's
        left to the class that extends it."""
        out = []
        seen = set()
        for name in [iface] + self.includes.get(iface, []):
            if name not in self.bodies:
                if name in ABSENT_MIXINS:
                    continue
                sys.exit(f"{iface} includes {name}, which is not in the WebIDL under {IDL} and not named absent")
            for line in self.bodies.get(name, []):
                for m in self.member(iface, line, interfaces):
                    if (m.kind, m.name) in seen:
                        continue
                    seen.add((m.kind, m.name))
                    out.append(m)
        return out

    def member(self, iface, line, interfaces):
        # `[SameObject] readonly attribute HTMLCollection images;` is one
        # line, and the attribute list in front says nothing this binding
        # reads, so it comes off before the member is matched.
        line = EXTENDED.sub("", line)
        if "static " in line or "Constructor" in line or "iterable" in line or "stringifier" in line:
            return []
        m = ATTR.match(line)
        if m:
            readonly, idl, nullable, name = m.group(1), m.group(2).strip(), m.group(3), m.group(4)
            ty = Type(idl, bool(nullable))
            why = self.refuse(iface, name, ty, [], interfaces)
            out = [Member(iface, "attr", name, ty, [], why)]
            if not readonly:
                out.append(Member(iface, "attr-set", name, None, [("value", ty)], why))
            return out
        m = OP.match(line)
        if m:
            idl, nullable, name, args = m.group(1).strip(), m.group(2), m.group(3), m.group(4)
            if idl in ("attribute", "readonly"):
                return []
            ret = Type(idl, bool(nullable))
            params, bad = self.params(args)
            why = bad or self.refuse(iface, name, ret, params, interfaces)
            return [Member(iface, "op", name, ret, params, why)]
        return []

    def params(self, args):
        out = []
        args = args.strip()
        if not args:
            return out, None
        for arg in args.split(","):
            arg = EXTENDED.sub("", arg.strip())
            # An optional argument is trailing in WebIDL, so what is left is
            # the required prefix and the browser applies its own defaults:
            # `createElement(name)` is the whole of what a program writes.
            if arg.startswith("optional ") or arg.startswith("..."):
                return out, None
            m = re.match(r"^([A-Za-z0-9_ ]+?)(\?)?\s+([A-Za-z_][A-Za-z0-9_]*)$", arg)
            if not m:
                return out, f"an argument this generator cannot read: `{arg}`"
            out.append((spell(m.group(3)), Type(m.group(1).strip(), bool(m.group(2)))))
        return out, None

    def refuse(self, iface, name, ret, params, interfaces):
        if (iface, name) in DENY:
            return DENY[(iface, name)]
        if ret is not None and ret.kind(self.enums, interfaces) is None:
            if ret.idl.endswith("EventHandler"):
                return "an `EventHandler`, which `addEventListener` is the spelling of here"
            return f"a `{ret.idl}`, which is not a type the table can spell"
        for _, ty in params:
            if ty.kind(self.enums, interfaces) in (None, "void"):
                return f"a `{ty.idl}` argument, which is not a type the table can spell"
        return None


# --------------------------------------------------------------- the writing


def main():
    idl = Idl()
    if not IDL.is_dir():
        sys.exit(f"no WebIDL under {IDL}")
    for path in sorted(IDL.glob("*.webidl")):
        idl.read(path)
    interfaces = set(INTERFACES)

    members = []
    for iface in INTERFACES:
        if iface not in idl.bodies:
            sys.exit(f"{iface} is not in the WebIDL under {IDL}")
        members.extend(idl.members(iface, interfaces))

    built = [m for m in members if not m.why]
    refused = [m for m in members if m.why]
    write_imports(idl, built, interfaces)
    write_wrappers(idl, built, interfaces)
    write_rt(idl, built, interfaces)
    write_api(idl, members, interfaces)
    write_js(idl, built, interfaces)
    write_ts(idl, built, interfaces)
    print(f"{len(INTERFACES)} interfaces: {len(built)} members built, {len(refused)} refused by name")


def c_params(idl, m, interfaces):
    """The C wrapper's parameters, as (declaration, argument) pairs for the
    import call. A handle crosses as its index, a string as its bytes and
    their length, a number as itself."""
    out = []
    for name, ty in m.params:
        kind = ty.kind(idl.enums, interfaces)
        if kind == "string" and ty.nullable:
            # `null` is the runtime's sentinel, and the page reads it as a
            # length of -1.
            out.append((f"TsString *{name}",
                        f"(void *){name} == tsi_null ? NULL : tsi_bytes({name}), "
                        f"(void *){name} == tsi_null ? -1 : (int32_t){name}->len"))
        elif kind == "string":
            out.append((f"TsString *{name}", f"tsi_bytes({name}), (int32_t){name}->len"))
        elif kind == "object":
            out.append((f"TsJsValue *{name}", f"tsi_js_idx({name})"))
        else:
            ctype = SCALARS[ty.idl][1]
            out.append((f"{ctype} {name}", name))
    return out


def write_imports(idl, built, interfaces):
    lines = [
        "// What the page answers for the DOM, one import per member.",
        "//",
        "// Generated by `runtime/browser/genidl.py` from the WebIDL beside it;",
        "// edit the generator, never this. `runtime/browser/dom.js` is the page's",
        "// side of the same list, written by the same parse.",
        "",
        "#pragma once",
        "",
        '#include "host.h"',
        "",
        "#define TS_DOM_IMPORT(name) __attribute__((import_module(\"dom\"), import_name(name)))",
        "",
        "// The model's own three, which no member of the surface writes: the",
        "// page forgetting a handle nobody holds, and the two halves of a",
        "// listener.",
        'TS_DOM_IMPORT("js_drop") void tsi_web_js_drop(int32_t idx);',
        'TS_DOM_IMPORT("window") int32_t tsi_web_dom_window(void);',
        'TS_DOM_IMPORT("document") int32_t tsi_web_dom_document(void);',
        'TS_DOM_IMPORT("dom_listen") void tsi_web_dom_listen(int32_t target, const char *type, int32_t type_len,',
        "                                                    int32_t id, int32_t once);",
        'TS_DOM_IMPORT("dom_unlisten") void tsi_web_dom_unlisten(int32_t target, const char *type, int32_t type_len,',
        "                                                        int32_t id);",
        "",
    ]
    for m in built:
        args = ["int32_t self"]
        for name, ty in m.params:
            kind = ty.kind(idl.enums, interfaces)
            if kind == "string":
                args.append(f"const char *{name}, int32_t {name}_len")
            elif kind == "object":
                args.append(f"int32_t {name}")
            else:
                args.append(f"{SCALARS[ty.idl][1]} {name}")
        kind = m.ret.kind(idl.enums, interfaces) if m.ret is not None else "void"
        # A string answered comes back as its length in the room, a handle as
        # its index, and both are an `int32_t` on the wire.
        ret = "void" if kind == "void" else (SCALARS[m.ret.idl][1] if kind == "scalar" else "int32_t")
        lines.append(f'TS_DOM_IMPORT("{m.key}") {ret} tsi_dom_{m.key}({", ".join(args)});')
    (HERE / "dom.h").write_text("\n".join(lines) + "\n")


def write_wrappers(idl, built, interfaces):
    lines = [
        "// The DOM's wrappers, one per member.",
        "//",
        "// Generated by `runtime/browser/genidl.py`; edit the generator, never",
        "// this. What each does is the marshalling `runtime/dom.c` describes: a",
        "// handle crosses as its index, a string as its bytes, and a string",
        "// answered comes back through the room.",
        "",
        '#include "dom.h"',
        "",
        '#include "text.h"',
        "",
    ]
    for m in built:
        params = c_params(idl, m, interfaces)
        decl = ", ".join(["TsJsValue *self"] + [d for d, _ in params])
        call = ", ".join(["tsi_js_idx(self)"] + [a for _, a in params])
        kind = m.ret.kind(idl.enums, interfaces) if m.ret is not None else "void"
        if kind == "string":
            lines.append(f"TsString *{m.helper}({decl}) {{")
            lines.append(f"  return tsi_js_string(tsi_dom_{m.key}({call}));")
        elif kind == "object":
            lines.append(f"TsJsValue *{m.helper}({decl}) {{")
            lines.append(f"  return tsi_js_wrap(tsi_dom_{m.key}({call}));")
        elif kind == "void":
            lines.append(f"void {m.helper}({decl}) {{")
            lines.append(f"  tsi_dom_{m.key}({call});")
        elif m.ret.idl == "boolean":
            lines.append(f"int32_t {m.helper}({decl}) {{")
            lines.append(f"  return tsi_dom_{m.key}({call});")
        else:
            lines.append(f"double {m.helper}({decl}) {{")
            lines.append(f"  return (double)tsi_dom_{m.key}({call});")
        lines.append("}")
        lines.append("")
    (ROOT / "runtime" / "dom_api.c").write_text("\n".join(lines) + "\n")


def rt_row(idl, m, interfaces):
    args = ["ptr"]
    for _, ty in m.params:
        kind = ty.kind(idl.enums, interfaces)
        args.append("ptr" if kind in ("string", "object") else ("i32" if SCALARS[ty.idl][1] == "int32_t" else "double"))
    kind = m.ret.kind(idl.enums, interfaces) if m.ret is not None else "void"
    if kind in ("string", "object"):
        ret = "ptr"
    elif kind == "void":
        ret = "void"
    elif m.ret.idl == "boolean":
        ret = "i32"
    else:
        ret = "double"
    return ret, args


def write_rt(idl, built, interfaces):
    lines = [
        "//! The DOM's helpers, which are `runtime/dom_api.c`'s.",
        "//!",
        "//! Generated by `runtime/browser/genidl.py`; edit the generator, never",
        "//! this. `just abi` is what holds this against the C.",
        "",
        "use super::{Flag, Rt, rt};",
        "",
        "pub(super) static MEMBERS: &[Rt] = &[",
        '    rt("ts_dom_add_listener", "double", &["ptr", "ptr", "ptr", "i32"], Flag::NOUNWIND),',
        '    rt("ts_dom_remove_listener", "void", &["ptr", "ptr", "double"], Flag::NOUNWIND),',
        '    rt("ts_js_dup", "void", &["ptr"], Flag::NOUNWIND),',
        '    rt("ts_js_drop", "void", &["ptr"], Flag::NOUNWIND),',
        '    rt("ts_dom_window", "ptr", &[], Flag::NOUNWIND),',
        '    rt("ts_dom_document", "ptr", &[], Flag::NOUNWIND),',
    ]
    for m in built:
        ret, args = rt_row(idl, m, interfaces)
        spelled = ", ".join(f'"{a}"' for a in args)
        lines.append(f'    rt("{m.helper}", "{ret}", &[{spelled}], Flag::NOUNWIND),')
    lines.append("];")
    (ROOT / "crates/tsllvm/src/rt/dom.rs").write_text("\n".join(lines) + "\n")


def api_ty(idl, ty, interfaces):
    kind = ty.kind(idl.enums, interfaces)
    if kind == "string":
        return "(Null<Str>)" if ty.nullable else "Str"
    if kind == "object":
        return "(Null<JsValue>)" if ty.nullable else "JsValue"
    if kind == "void":
        return "Void"
    return "Bool" if ty.idl == "boolean" else "Num"


def write_api(idl, members, interfaces):
    lines = [
        "//! `tsllvm:dom/raw`: the Web platform's own interfaces, as calls over a",
        "//! handle.",
        "//!",
        "//! Generated by `runtime/browser/genidl.py` from the WebIDL under",
        "//! `runtime/browser/webidl/`; edit the generator, never this. The same",
        "//! parse writes `crates/tsllvm/src/rt/dom.rs`, `runtime/dom_api.c` and the",
        "//! page's side of every import, so a member, its helper and the page",
        "//! agree about arity by construction.",
        "//!",
        "//! This is the table, and it takes what a table can spell: a `JsValue`,",
        "//! a string, a number and a boolean. What a program is meant to write",
        "//! against is `tsllvm:dom`, the classes in `lib/@tsllvm/dom/`, where an",
        "//! `Element` is a class holding one of these handles.",
        "",
        "use super::*;",
        "",
        "members! {",
        '    "tsllvm:dom/raw" {',
        "        fn addEventListener(JsValue, Str, (Fn(JsValue) -> Void), Bool) -> Num =",
        '            Lower::Rt("ts_dom_add_listener", &[At(0), At(1), At(2), At(3)]);',
        "        fn removeEventListener(JsValue, Str, Num) -> Void =",
        '            Lower::Rt("ts_dom_remove_listener", &[At(0), At(1), At(2)]);',
        "        // The two the page hands over rather than a call answering: a",
        "        // handle has to come from somewhere, and these are where.",
        '        fn window() -> JsValue = Lower::Rt("ts_dom_window", &[]);',
        '        fn document() -> JsValue = Lower::Rt("ts_dom_document", &[]);',
    ]
    for m in members:
        params = ", ".join(["JsValue"] + [api_ty(idl, ty, interfaces) for _, ty in m.params])
        ret = api_ty(idl, m.ret, interfaces) if m.ret is not None else "Void"
        lines.append("")
        if m.why:
            lines.append(f"        // {m.why}")
            lines.append(f"        fn {m.fn}({params}) -> {ret} = Lower::Todo;")
            continue
        at = ", ".join(f"At({i})" for i in range(len(m.params) + 1))
        lines.append(f"        fn {m.fn}({params}) -> {ret} =")
        lines.append(f'            Lower::Rt("{m.helper}", &[{at}]);')
    lines.append("    }")
    lines.append("}")
    (ROOT / "crates/tsllvm/src/api/dom.rs").write_text("\n".join(lines) + "\n")


def write_js(idl, built, interfaces):
    lines = [
        "// The page's side of the DOM's imports, one per member.",
        "//",
        "// Generated by `runtime/browser/genidl.py`; edit the generator, never",
        "// this. `tsllvm.js` loads this only where the module imports it, which",
        "// is a program that reaches `tsllvm:dom` and no other.",
        "",
        "export function imports(host) {",
        "  const h = (idx) => host.value(idx);",
        "  const s = (ptr, len) => (len < 0 ? null : host.text(ptr, len));",
        "  const put = (v) => host.hold(v);",
        "  const out = (v) => host.give(v);",
        "  return {",
        "    js_drop: (idx) => host.release(idx),",
        "    dom_listen: (target, type, len, id, once) => host.listen(target, s(type, len), id, once),",
        "    dom_unlisten: (target, type, len, id) => host.unlisten(target, s(type, len), id),",
        "    window: () => put(globalThis.window),",
        "    document: () => put(globalThis.document),",
    ]
    for m in built:
        args = ["self"]
        js = []
        for name, ty in m.params:
            kind = ty.kind(idl.enums, interfaces)
            if kind == "string":
                args.extend([name, f"{name}_len"])
                js.append(f"s({name}, {name}_len)")
            elif kind == "object":
                args.append(name)
                js.append(f"h({name})")
            else:
                args.append(name)
                js.append(name if ty.idl != "boolean" else f"!!{name}")
        call = ", ".join(js)
        if m.kind == "attr":
            body = f"h(self).{m.name}"
        elif m.kind == "attr-set":
            body = f"h(self).{m.name} = {call}"
        else:
            body = f"h(self).{m.name}({call})"
        kind = m.ret.kind(idl.enums, interfaces) if m.ret is not None else "void"
        if kind == "string":
            body = f"out({body})"
        elif kind == "object":
            body = f"put({body})"
        elif m.ret is not None and m.ret.idl == "boolean":
            body = f"({body}) ? 1 : 0"
        lines.append(f'    {m.key}: ({", ".join(args)}) => {body},')
    lines.append("  };")
    lines.append("}")
    (HERE / "dom.js").write_text("\n".join(lines) + "\n")


def ts_ty(idl, ty, interfaces, out):
    kind = ty.kind(idl.enums, interfaces)
    if kind == "string":
        return "string | null" if ty.nullable else "string"
    if kind == "object":
        name = ty.idl if ty.idl in interfaces else "JsHandle"
        return f"{name} | null" if ty.nullable else name
    if kind == "void":
        return "void"
    return "boolean" if ty.idl == "boolean" else "number"


def ts_arg(idl, name, ty, interfaces):
    """The argument at a call, which for a class is the handle inside it."""
    if ty.kind(idl.enums, interfaces) != "object":
        return name
    return f"{name}?.raw ?? null" if ty.nullable else f"{name}.raw"


def write_ts(idl, built, interfaces):
    lines = [
        "// The DOM, as the classes the Web platform names.",
        "//",
        "// Generated by `runtime/browser/genidl.py`; edit the generator, never",
        "// this. Each class holds one handle, which is a value the page keeps",
        "// and this side counts, so a program writes `element.textContent` and",
        "// what crosses is an index and a string.",
        "",
        'import * as raw from "tsllvm:dom/raw";',
        "",
        "/// A value the page holds, which is the type the checker knows by",
        "/// that name: everything below is one of these with the interface's",
        "/// members over it.",
        "export type JsHandle = JsValue;",
        "",
    ]
    by_iface = {}
    for m in built:
        by_iface.setdefault(m.iface, []).append(m)
    for iface in INTERFACES:
        base = idl.bases.get(iface)
        extends = f" extends {base}" if base in interfaces else ""
        lines.append(f"export class {iface}{extends} {{")
        if not extends:
            lines.append("  readonly raw: JsHandle;")
            lines.append("  constructor(raw: JsHandle) { this.raw = raw; }")
        if iface == "EventTarget":
            lines.append("  /// A listener, which is a closure this side keeps and a number the")
            lines.append("  /// page holds: a function is not a value a page's table can hold, so")
            lines.append("  /// what crosses is that number and what comes back is the event as a")
            lines.append("  /// handle. The answer is the number `removeEventListener` takes.")
            lines.append("  addEventListener(type: string, listener: (event: Event) => void, once = false): number {")
            lines.append("    return raw.addEventListener(this.raw, type, (h: JsHandle) => listener(new Event(h)), once);")
            lines.append("  }")
            lines.append("  removeEventListener(type: string, id: number): void {")
            lines.append("    raw.removeEventListener(this.raw, type, id);")
            lines.append("  }")
        for m in by_iface.get(iface, []):
            ret = ts_ty(idl, m.ret, interfaces, True) if m.ret is not None else "void"
            args = ", ".join(f"{name}: {ts_ty(idl, ty, interfaces, False)}" for name, ty in m.params)
            call_args = "".join(", " + ts_arg(idl, name, ty, interfaces) for name, ty in m.params)
            wrap_open, wrap_close = "", ""
            if m.ret is not None and m.ret.kind(idl.enums, interfaces) == "object":
                name = m.ret.idl if m.ret.idl in interfaces else None
                if name:
                    wrap_open, wrap_close = f"wrap{name}(", ")"
            if m.kind == "attr":
                lines.append(f"  get {m.name}(): {ret} {{ return {wrap_open}raw.{m.fn}(this.raw){wrap_close}; }}")
            elif m.kind == "attr-set":
                arg = ts_arg(idl, "value", m.params[0][1], interfaces)
                lines.append(f"  set {m.name}(value: {ts_ty(idl, m.params[0][1], interfaces, False)}) {{ raw.{m.fn}(this.raw, {arg}); }}")
            elif ret == "void":
                lines.append(f"  {m.name}({args}): void {{ raw.{m.fn}(this.raw{call_args}); }}")
            else:
                lines.append(f"  {m.name}({args}): {ret} {{ return {wrap_open}raw.{m.fn}(this.raw{call_args}){wrap_close}; }}")
        lines.append("}")
        lines.append("")
    for iface in INTERFACES:
        lines.append(f"function wrap{iface}(h: JsHandle | null): {iface} | null {{")
        lines.append(f"  return h === null ? null : new {iface}(h);")
        lines.append("}")
    lines.append("")
    lines.append("/// The page itself, and the document in it. A handle has to come from")
    lines.append("/// somewhere, and these two are where: everything else is reached")
    lines.append("/// through them.")
    lines.append("export const window = new Window(raw.window());")
    lines.append("export const document = new Document(raw.document());")
    (ROOT / "lib/@tsllvm/dom/index.ts").write_text("\n".join(lines) + "\n")


if __name__ == "__main__":
    main()
