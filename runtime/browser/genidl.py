#!/usr/bin/env python3
"""The DOM binding, written from the standard's own WebIDL.

`runtime/vendor/raylib/genshim.py` is the same idea over `raylib.h`: one parse
writes every half, so a member, the helper behind it and the page's side of it
cannot disagree about arity. What this one parses is the WebIDL under
`runtime/browser/webidl/`, which is the Web platform's own interface
definitions, and what it writes is six halves:

    runtime/browser/dom.h            the imports, one per member
    runtime/dom_api.c                the C wrappers the table names
    crates/ferrits/src/rt/dom.rs      what the compiler may call
    crates/ferrits/src/api/dom.rs     what a program may call, and how it lowers
    runtime/browser/dom.js           the page's side of the imports
    lib/@ferrits/dom/index.ts         the classes a program writes against

A member whose types this cannot spell is declared and refused by name rather
than left out, which is the project's rule and what makes the gap countable:
`Lower::Todo` in the table, and the reason in a comment above it. The parse
therefore reads whole statements rather than lines, so a member written over
two lines, one typed `sequence<T>` or one behind a `[ChromeOnly]` on the line
above is seen and named rather than dropped. A constructor is read off the
declaration's own attributes, where these files spell it, and becomes the
class's second constructor beside the one over a handle; a callback of the
observers' shape is a closure kept under a number, as a listener is; a
`sequence<T>` argument is staged item by item as a variadic is; and an
interface the standard indexes gets `[Symbol.iterator]` over `item(i)`.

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
    "FocusEvent",
    "WheelEvent",
    "PointerEvent",
    "DragEvent",
    "TouchEvent",
    "Touch",
    "TouchList",
    "CustomEvent",
    "ClipboardEvent",
    "ErrorEvent",
    "MessageEvent",
    "ProgressEvent",
    "PromiseRejectionEvent",
    "DataTransfer",
    "DataTransferItemList",
    "DataTransferItem",
    "Blob",
    "File",
    "FileList",
    "Node",
    "Document",
    "DocumentFragment",
    "ShadowRoot",
    "DocumentType",
    "CharacterData",
    "Text",
    "Comment",
    "Attr",
    "NamedNodeMap",
    "Element",
    "HTMLElement",
    "HTMLAnchorElement",
    "HTMLAreaElement",
    "HTMLBRElement",
    "HTMLBodyElement",
    "HTMLButtonElement",
    "HTMLCanvasElement",
    "HTMLDListElement",
    "HTMLDataElement",
    "HTMLDataListElement",
    "HTMLDetailsElement",
    "HTMLDialogElement",
    "HTMLDivElement",
    "HTMLFieldSetElement",
    "HTMLFormElement",
    "HTMLHRElement",
    "HTMLHeadElement",
    "HTMLHeadingElement",
    "HTMLHtmlElement",
    "HTMLIFrameElement",
    "HTMLImageElement",
    "HTMLInputElement",
    "HTMLLIElement",
    "HTMLLabelElement",
    "HTMLLegendElement",
    "HTMLLinkElement",
    "HTMLMapElement",
    "HTMLMediaElement",
    "HTMLAudioElement",
    "HTMLVideoElement",
    "HTMLMenuElement",
    "HTMLMetaElement",
    "HTMLMeterElement",
    "HTMLModElement",
    "HTMLOListElement",
    "HTMLOptGroupElement",
    "HTMLOptionElement",
    "HTMLOutputElement",
    "HTMLParagraphElement",
    "HTMLPictureElement",
    "HTMLPreElement",
    "HTMLProgressElement",
    "HTMLQuoteElement",
    "HTMLSelectElement",
    "HTMLSlotElement",
    "HTMLSourceElement",
    "HTMLSpanElement",
    "HTMLStyleElement",
    "HTMLTableCaptionElement",
    "HTMLTableCellElement",
    "HTMLTableColElement",
    "HTMLTableElement",
    "HTMLTableRowElement",
    "HTMLTableSectionElement",
    "HTMLTemplateElement",
    "HTMLTextAreaElement",
    "HTMLTimeElement",
    "HTMLTitleElement",
    "HTMLTrackElement",
    "HTMLUListElement",
    "Window",
    "Location",
    "History",
    "Navigator",
    "Clipboard",
    "Screen",
    "MediaQueryList",
    "NodeList",
    "HTMLCollection",
    "HTMLOptionsCollection",
    "DOMTokenList",
    "DOMRect",
    "DOMRectReadOnly",
    "CSSStyleDeclaration",
    "Storage",
    "Performance",
    "AbstractRange",
    "Range",
    "Selection",
    "StyleSheet",
    "CSSStyleSheet",
    "StyleSheetList",
    "CSSRule",
    "CSSStyleRule",
    "CSSRuleList",
    "MediaList",
    "ResizeObserver",
    "ResizeObserverEntry",
    "ResizeObserverSize",
    "MutationObserver",
    "MutationRecord",
    "IntersectionObserver",
    "IntersectionObserverEntry",
]

# What `document.createElement(tag)` answers, by tag, which is TypeScript's
# own `HTMLElementTagNameMap`. A tag not here is an `HTMLElement`, which is
# what a page's document answers for every tag it has no interface for.
TAGS = {
    "a": "HTMLAnchorElement", "area": "HTMLAreaElement", "audio": "HTMLAudioElement",
    "blockquote": "HTMLQuoteElement", "body": "HTMLBodyElement", "br": "HTMLBRElement",
    "button": "HTMLButtonElement", "canvas": "HTMLCanvasElement", "caption": "HTMLTableCaptionElement",
    "col": "HTMLTableColElement", "colgroup": "HTMLTableColElement", "data": "HTMLDataElement",
    "datalist": "HTMLDataListElement", "del": "HTMLModElement", "details": "HTMLDetailsElement",
    "dialog": "HTMLDialogElement", "div": "HTMLDivElement", "dl": "HTMLDListElement",
    "fieldset": "HTMLFieldSetElement", "form": "HTMLFormElement", "h1": "HTMLHeadingElement",
    "h2": "HTMLHeadingElement", "h3": "HTMLHeadingElement", "h4": "HTMLHeadingElement",
    "h5": "HTMLHeadingElement", "h6": "HTMLHeadingElement", "head": "HTMLHeadElement",
    "hr": "HTMLHRElement", "html": "HTMLHtmlElement", "iframe": "HTMLIFrameElement",
    "img": "HTMLImageElement", "input": "HTMLInputElement", "ins": "HTMLModElement",
    "label": "HTMLLabelElement", "legend": "HTMLLegendElement", "li": "HTMLLIElement",
    "link": "HTMLLinkElement", "map": "HTMLMapElement", "menu": "HTMLMenuElement",
    "meta": "HTMLMetaElement", "meter": "HTMLMeterElement", "ol": "HTMLOListElement",
    "optgroup": "HTMLOptGroupElement", "option": "HTMLOptionElement", "output": "HTMLOutputElement",
    "p": "HTMLParagraphElement", "picture": "HTMLPictureElement", "pre": "HTMLPreElement",
    "progress": "HTMLProgressElement", "q": "HTMLQuoteElement", "select": "HTMLSelectElement",
    "slot": "HTMLSlotElement", "source": "HTMLSourceElement", "span": "HTMLSpanElement",
    "style": "HTMLStyleElement", "table": "HTMLTableElement", "tbody": "HTMLTableSectionElement",
    "td": "HTMLTableCellElement", "template": "HTMLTemplateElement", "textarea": "HTMLTextAreaElement",
    "tfoot": "HTMLTableSectionElement", "th": "HTMLTableCellElement", "thead": "HTMLTableSectionElement",
    "time": "HTMLTimeElement", "title": "HTMLTitleElement", "tr": "HTMLTableRowElement",
    "track": "HTMLTrackElement", "ul": "HTMLUListElement", "video": "HTMLVideoElement",
}

# Members written by hand in `runtime/dom.c` because what they take is a
# function, which is not a value a page's table can hold: a listener and a
# frame callback cross as a number this side keeps the closure under. The
# generated line for each is left out, the hand-written one being the built
# one.
HAND = {
    ("EventTarget", "addEventListener"),
    ("EventTarget", "removeEventListener"),
    ("Window", "requestAnimationFrame"),
    ("Window", "cancelAnimationFrame"),
}

# What a WebIDL scalar is here: the table's type, the C type on the wire and
# in the wrapper, and the TypeScript type.
SCALARS = {
    "boolean": ("Bool", "int32_t", "boolean"),
    "byte": ("Num", "int32_t", "number"),
    "octet": ("Num", "int32_t", "number"),
    "short": ("Num", "int32_t", "number"),
    "unsigned short": ("Num", "int32_t", "number"),
    "long": ("Num", "int32_t", "number"),
    "unsigned long": ("Num", "int32_t", "number"),
    "long long": ("Num", "double", "number"),
    "unsigned long long": ("Num", "double", "number"),
    "float": ("Num", "double", "number"),
    "unrestricted float": ("Num", "double", "number"),
    "double": ("Num", "double", "number"),
    "unrestricted double": ("Num", "double", "number"),
    "DOMHighResTimeStamp": ("Num", "double", "number"),
    "EpochTimeStamp": ("Num", "double", "number"),
}

STRINGS = {"DOMString", "USVString", "ByteString", "CSSOMString"}

# The last word of a multi-word scalar, which is not a member's name.
TYPE_WORDS = {"long", "short", "double", "float", "octet", "byte", "boolean", "any", "object", "undefined"}

# A mixin an interface includes whose file is not vendored, with why it is
# not: an `includes` naming one not here and not in this list stops the
# generator, since a member dropped without a word is the one failure this
# project does not allow.
ABSENT_MIXINS = {
    "Animatable": "the Web Animations API, which has no file in the WebIDL this reads from",
    "FontFaceSource": "the CSS Font Loading API",
    "GlobalCrypto": "`crypto` is this runtime's own, `runtime/crypto.c`",
    "GlobalU2F": "a Mozilla extension",
    "PopoverInvokerElement": "the popover API",
    "XPathEvaluator": "XPath",
    "BrowserElement": "`<iframe mozbrowser>`, a Gecko extension",
}

# Members this generator will not write whatever their types say, each with
# why. `innerHTML` is the one that is refused rather than unspellable: a
# string the page parses as markup is how a page is broken into, and the
# surface has `textContent` and `append` for what it is used for.
DENY = {
    ("Element", "innerHTML"): "a page parses this as markup, which is how one is broken into",
    ("Element", "outerHTML"): "a page parses this as markup, which is how one is broken into",
    ("Element", "insertAdjacentHTML"): "a page parses this as markup, which is how one is broken into",
    ("Element", "setHTMLUnsafe"): "a page parses this as markup, which is how one is broken into",
    ("ShadowRoot", "innerHTML"): "a page parses this as markup, which is how one is broken into",
    ("ShadowRoot", "setHTMLUnsafe"): "a page parses this as markup, which is how one is broken into",
    ("Document", "write"): "a document written into after loading replaces itself",
    ("Document", "writeln"): "a document written into after loading replaces itself",
    ("Document", "parseHTMLUnsafe"): "a page parses this as markup, which is how one is broken into",
    ("Window", "eval"): "a page evaluating source it was handed is how one is broken into",
    ("HTMLIFrameElement", "srcdoc"): "a page parses this as markup, which is how one is broken into",
}

# The extended attributes that mean a member is not every page's: Gecko's own
# UI, a preference, a function deciding exposure at run time, or an origin
# trial. A member under one is refused by name rather than built against a
# browser that has not got it.
GATED = {
    "ChromeOnly": "a `[ChromeOnly]` member, which Gecko exposes to its own UI and to no page",
    "Pref": "a member behind a Gecko preference, which no other browser has by that name",
    "Func": "a member whose exposure Gecko decides at run time",
    "Trial": "a member in an origin trial",
    "LegacyNoInterfaceObject": None,
}

# The gates in these files that every current browser has since passed: the
# files are a snapshot, and Shadow DOM, unprefixed fullscreen, pointer events
# and the rest of these shipped everywhere after it was taken. A gate named
# here is read as no gate; one not named is a refusal by name.
UNGATED = {
    "nsDocument::IsShadowDOMEnabled",
    "nsTextNode::IsShadowDOMEnabled",
    "nsDocument::IsUnprefixedFullscreenEnabled",
    "nsIDocument::IsUnprefixedFullscreenEnabled",
    "nsDocument::IsWebAnimationsEnabled",
    "nsGlobalWindowInner::IsWindowPrintEnabled",
    "dom.w3c_pointer_events.enabled",
    "dom.element.popover.enabled",
    "dom.input_events.beforeinput.enabled",
    "dom.dialog_element.enabled",
    "dom.forms.inputmode",
    "dom.forms.datetime",
    "beacon.enabled",
    "dom.IntersectionObserver.enabled",
    "mozilla::dom::DOMPrefs::PromiseRejectionEventsEnabled",
    # Touch Events, which every browser implements and Gecko exposes on a
    # desktop only where there is a touchscreen: the surface is the
    # standard's and is built, and a program that constructs a `Touch` in a
    # desktop Firefox is told by name that the page has no such global,
    # which is the same answer a page with no sound card gives `audio.open`.
    "mozilla::dom::Touch::PrefEnabled",
    "mozilla::dom::TouchList::PrefEnabled",
    "mozilla::dom::TouchEvent::PrefEnabled",
}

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
    "self", "raw",
}


def spell(name):
    return name + "_" if name in RESERVED else name


def cap(name):
    return name[0].upper() + name[1:]


def lower_head(name):
    """`HTMLElement` as `htmlElement` and `Element` as `element`: the leading
    acronym is lowered whole, keeping the letter that starts the next word."""
    i = 0
    while i < len(name) and name[i].isupper():
        i += 1
    if i == 0:
        return name
    if i == len(name):
        return name.lower()
    if i == 1:
        return name[0].lower() + name[1:]
    return name[: i - 1].lower() + name[i - 1:]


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


# ---------------------------------------------------------------- the types


class Type:
    """A WebIDL type: a name, whether it may be null, and its arguments where
    it is `sequence<T>`, `Promise<T>`, `FrozenArray<T>`, `record<K, V>` or
    a union written `(A or B)`, which is the name `union`."""

    def __init__(self, idl, nullable=False, args=None):
        self.idl = idl
        self.nullable = nullable
        self.args = args or []

    def __str__(self):
        if self.idl == "union":
            s = "(" + " or ".join(str(a) for a in self.args) + ")"
        elif self.args:
            s = f"{self.idl}<{', '.join(str(a) for a in self.args)}>"
        else:
            s = self.idl
        return s + ("?" if self.nullable else "")

    def resolved(self, idl):
        """This type with a typedef followed: `BlobPart` is the union it
        names, and a `?` on the alias stays on the result."""
        if self.idl in idl.typedefs and not self.args:
            inner = idl.typedefs[self.idl].resolved(idl)
            return Type(inner.idl, inner.nullable or self.nullable, inner.args)
        return self

    def kind(self, idl):
        """What this is on the wire, or None for a type the table cannot
        spell. `dict` and `staged` are for parameters and the sequences and
        promises for results, and `spell_why` says which is which."""
        r = self.resolved(idl)
        if r is not self:
            return r.kind(idl)
        if self.idl in SCALARS:
            return "bool" if self.idl == "boolean" else "num"
        if self.idl in STRINGS or self.idl in idl.enums:
            return "str"
        if self.idl in ("void", "undefined"):
            return "void"
        if self.idl in idl.wanted:
            return "obj"
        if self.idl in ("sequence", "FrozenArray") and len(self.args) == 1 and not self.nullable:
            inner = self.args[0].kind(idl)
            if inner == "str" and not self.args[0].nullable:
                return "seq_str"
            if inner == "obj" and not self.args[0].nullable:
                return "seq_obj"
            return None
        if self.idl == "Promise" and len(self.args) == 1 and not self.nullable:
            inner = self.args[0].kind(idl)
            if inner in ("void", "str", "obj", "num") and not self.args[0].nullable:
                return "promise_" + inner
            return None
        if self.idl in idl.dicts and not self.nullable:
            return "dict" if idl.dict_fields(self.idl) is not None else None
        return None

    def kind_in(self, idl):
        """What this is on the wire where the value flows into the page: a
        parameter or a dictionary member. Two more shapes are spellable
        there than as a result. A union of interfaces is a handle, since
        all the call needs of it is `.raw`, where a union answered could
        not say which class to make. A callback taking a sequence of
        handles and a handle, which is what the three observers take, is a
        closure this side keeps and a number the page holds, exactly as a
        listener is."""
        k = self.kind(idl)
        if k is not None:
            return k
        r = self.resolved(idl)
        if r.idl == "union" and all(a.kind(idl) == "obj" and not a.nullable for a in r.args):
            return "obj"
        if r.idl in idl.callbacks and not r.nullable and self.callback_shape(idl) is not None:
            return "cb"
        return None

    def callback_shape(self, idl):
        """`(sequence<A>, B)` answering nothing: the element and the
        observer, or None for a callback of another shape."""
        sig = idl.callbacks.get(self.resolved(idl).idl)
        if not sig:
            return None
        ret, params = sig
        if ret.kind(idl) != "void" or len(params) != 2:
            return None
        seq, obs = params[0].ty, params[1].ty
        if seq.kind(idl) != "seq_obj" or obs.kind(idl) != "obj":
            return None
        return (seq.args[0].idl, obs.idl)

    def union_alts(self, idl):
        """The alternatives of a union a staged item may be, and the ones it
        may not: a `BlobPart` is a `Blob` or a string here and a
        `BufferSource` is named as not carried."""
        r = self.resolved(idl)
        alts = r.args if r.idl == "union" else [r]
        ok = [a for a in alts if a.kind(idl) in ("str", "obj") and not a.nullable]
        dropped = [str(a) for a in alts if a not in ok]
        return ok, dropped

    def why(self, idl, where):
        """The sentence for a type the table cannot spell."""
        shown = str(self)
        r = self.resolved(idl)
        if self.idl.endswith("EventHandler"):
            return "an `EventHandler`, which `addEventListener` is the spelling of here"
        if r.idl in idl.dicts and idl.dict_fields(r.idl) is None:
            bad = idl.dict_bad_field(r.idl)
            return f"a `{shown}` {where}, whose required member `{bad[0]}` is a `{bad[1]}`"
        if r.idl in idl.callbacks:
            return (f"a `{shown}` {where}, which is a callback of a shape this binding does not carry: "
                    "a function crosses only as the observers' `(entries, observer)`")
        article = "an" if shown[0].lower() in "aeiou" else "a"
        return f"{article} `{shown}` {where}, which is not a type the table can spell"


def split_top(text, sep):
    """Split at `sep` outside parentheses, brackets and angle brackets."""
    out = []
    depth = 0
    cur = []
    for c in text:
        if c in "(<[{":
            depth += 1
        elif c in ")>]}":
            depth -= 1
        if c == sep and depth == 0:
            out.append("".join(cur))
            cur = []
        else:
            cur.append(c)
    out.append("".join(cur))
    return [s.strip() for s in out if s.strip()]


def parse_type(text):
    text = text.strip()
    text = re.sub(r"^\[[^\]]*\]\s*", "", text)
    nullable = False
    if text.endswith("?"):
        nullable = True
        text = text[:-1].strip()
    if text.startswith("(") and text.endswith(")"):
        parts = re.split(r"\s+or\s+", text[1:-1].strip())
        # `or` inside a nested union or a generic is not this union's.
        alts = []
        depth = 0
        cur = []
        for tok in re.split(r"(\s+or\s+)", text[1:-1].strip()):
            if tok.strip() == "or" and depth == 0:
                alts.append("".join(cur))
                cur = []
                continue
            depth += tok.count("(") + tok.count("<") - tok.count(")") - tok.count(">")
            cur.append(tok)
        alts.append("".join(cur))
        del parts
        return Type("union", nullable, [parse_type(a) for a in alts])
    m = re.match(r"^([A-Za-z_][A-Za-z0-9_]*)\s*<(.*)>$", text)
    if m:
        return Type(m.group(1), nullable, [parse_type(a) for a in split_top(m.group(2), ",")])
    return Type(text, nullable)


# --------------------------------------------------------------- the members


class Param:
    def __init__(self, name, ty, optional=False, default=None, variadic=False):
        self.name = spell(name)
        self.idl_name = name
        self.ty = ty
        self.optional = optional
        self.default = default
        self.variadic = variadic


class Member:
    def __init__(self, iface, kind, name, ret, params, attrs, why=None, indexed=False):
        self.iface = iface
        self.kind = kind          # "attr", "attr-set", "op", "ctor" or "static"
        self.name = name
        self.ret = ret            # a Type or None
        self.params = params      # [Param]
        self.attrs = attrs        # the extended attributes, as written
        self.why = why            # refused, and the sentence saying so
        # The standard's anonymous indexed getter, which is `list[i]` and has
        # no name: the page reads it by index, the class does not offer it as
        # a method the standard has not got, and the iterator walks it.
        self.indexed = indexed

    @property
    def fn(self):
        """The name in the table, which is the interface and the member in
        one camel word: `documentGetElementById`, `elementClassNameGet`."""
        if self.kind == "ctor":
            return "new" + self.iface
        suffix = {"attr": "Get", "attr-set": "Set", "op": "", "static": ""}[self.kind]
        return lower_head(self.iface) + cap(self.name) + suffix


class Variant:
    """One arity of one member: the parameters a call passes, which is the
    required ones and some prefix of the optional ones, or the required ones
    and a variadic tail the program stages first."""

    def __init__(self, member, params, suffix, staged=None, staged_at=None, narrowed=None, why=None):
        self.member = member
        self.params = params      # what crosses in the call, the staged one left out
        self.suffix = suffix
        self.staged = staged      # the Param the program stages first, or None
        self.staged_at = staged_at  # where in the page's call the staged list goes
        self.narrowed = narrowed  # (name, [alternatives not carried]) of the staged item's union
        self.why = why

    @property
    def fn(self):
        m = self.member
        if m.kind == "attr":
            return m.fn
        if m.kind == "attr-set":
            return m.fn
        return m.fn + self.suffix

    @property
    def key(self):
        m = self.member
        if m.kind == "ctor":
            return f"{m.iface}{self.suffix}_new"
        tail = {"attr": "_get", "attr-set": "_set", "op": "", "static": "_static"}[m.kind]
        return f"{m.iface}_{m.name}{self.suffix}{tail}"

    @property
    def helper(self):
        return "ts_dom_" + snake(self.key)

    @property
    def has_self(self):
        return self.member.kind not in ("ctor", "static")


class Dictionary:
    def __init__(self, name, base, fields):
        self.name = name
        self.base = base
        self.fields = fields      # [(name, Type, required, default)]


# ---------------------------------------------------------------- the parse


def strip_comments(text):
    text = re.sub(r"/\*.*?\*/", "", text, flags=re.S)
    out = []
    for line in text.splitlines():
        in_str = False
        for i, c in enumerate(line):
            if c == '"':
                in_str = not in_str
            elif c == "/" and not in_str and line[i:i + 2] == "//":
                line = line[:i]
                break
        out.append(line)
    return "\n".join(out)


# A statement's extended attributes, which may be several `[...]` groups and
# may sit on the line above the member they belong to.
EXT = re.compile(r"^\s*\[([^\]]*)\]\s*")

# A declaration and the extended attributes in front of it, which are where
# these files spell a constructor (`[Constructor(DOMString type, ...)]`) and
# where a gate on a whole interface sits.
DECL = re.compile(
    r"((?:\[[^\]]*\]\s*)*)(partial\s+)?(callback\s+interface|interface|dictionary|enum|namespace)\s+"
    r"(mixin\s+)?([A-Za-z_][A-Za-z0-9_]*)\s*(?::\s*([A-Za-z_][A-Za-z0-9_]*))?\s*\{"
)
INCLUDES = re.compile(r"^\s*([A-Za-z_][A-Za-z0-9_]*)\s+includes\s+([A-Za-z_][A-Za-z0-9_]*)\s*$")
CALLBACK = re.compile(r"^\s*callback\s+([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.+?)\s*\((.*)\)\s*$", re.S)
TYPEDEF = re.compile(r"^\s*typedef\s+(.+?)\s+([A-Za-z_][A-Za-z0-9_]*)\s*$", re.S)


class Idl:
    """Every interface, mixin, dictionary, enum and callback in the files
    handed over. The parse is deliberately shallow: it reads the shapes the
    Web platform's own files are written in and nothing more, and what it
    does not recognise inside an interface is reported rather than skipped."""

    def __init__(self):
        self.bodies = {}      # interface or mixin -> [(statement, the declaration's attributes)]
        self.bases = {}
        self.includes = {}
        self.enums = {}       # name -> [value]
        self.dicts = {}       # name -> Dictionary
        self.callbacks = {}   # name -> (Type, [Param])
        self.typedefs = {}    # name -> Type
        self.ctors = {}       # interface -> [(arguments as written, the declaration's attributes)]
        self.wanted = set()
        self._dict_fields = {}
        self._dict_bad = {}
        self._dict_out = {}
        self.unread = []      # (interface, statement) this parse could not read
        self.indexers = 0     # anonymous getters, setters, iterables
        self.indexed = {}     # interface -> the Type `item(i)` answers, or `iterable<T>`'s T

    def read(self, path):
        text = strip_comments(path.read_text())
        pos = 0
        while True:
            m = DECL.search(text, pos)
            if not m:
                break
            attrs, partial, what, name, base = m.group(1), m.group(2), m.group(3), m.group(5), m.group(6)
            depth = 1
            i = m.end()
            while i < len(text) and depth:
                depth += text[i] == "{"
                depth -= text[i] == "}"
                i += 1
            body = text[m.end():i - 1]
            head = text[pos:m.start()]
            self.read_loose(head)
            pos = i
            decl_attrs, _ = take_ext(attrs)
            if what == "enum":
                self.enums[name] = re.findall(r'"([^"]*)"', body)
            elif what == "dictionary":
                fields = [self.dict_field(s) for s in split_top(body, ";")]
                have = self.dicts.get(name)
                if have:
                    have.fields.extend(fields)
                else:
                    self.dicts[name] = Dictionary(name, base, fields)
            elif what in ("interface", "callback interface"):
                if base:
                    self.bases[name] = base
                # A gate on the declaration gates every member under it,
                # and a partial's gate only the partial's.
                gates = [a for a in decl_attrs if a.partition("=")[0].strip() in GATED]
                self.bodies.setdefault(name, []).extend((s, gates) for s in split_top(body, ";"))
                if not partial:
                    for a in decl_attrs:
                        cm = re.match(r"^Constructor\s*(?:\((.*)\))?$", a, flags=re.S)
                        if cm:
                            self.ctors.setdefault(name, []).append((cm.group(1) or "", gates))
        self.read_loose(text[pos:])

    def read_loose(self, text):
        for stmt in split_top(text, ";"):
            m = INCLUDES.match(stmt)
            if m:
                self.includes.setdefault(m.group(1), []).append(m.group(2))
                continue
            m = CALLBACK.match(stmt)
            if m:
                params, bad = self.params(m.group(3))
                self.callbacks[m.group(1)] = (parse_type(m.group(2)), params if bad is None else [])
                continue
            m = TYPEDEF.match(stmt)
            if m:
                self.typedefs[m.group(2)] = parse_type(m.group(1))

    def dict_field(self, stmt):
        stmt = stmt.strip()
        attrs, stmt = take_ext(stmt)
        required = stmt.startswith("required ")
        if required:
            stmt = stmt[len("required "):]
        default = None
        if "=" in stmt:
            stmt, default = [s.strip() for s in stmt.split("=", 1)]
        parts = stmt.rsplit(None, 1)
        if len(parts) != 2:
            sys.exit(f"a dictionary member this generator cannot read: `{stmt}`")
        return (parts[1], parse_type(parts[0]), required, default)

    def dict_chain(self, name):
        out = []
        seen = set()
        while name and name not in seen:
            seen.add(name)
            d = self.dicts.get(name)
            if not d:
                return None
            out.append(d)
            name = d.base
        return out

    def dict_fields(self, name):
        """The flattened members, base first. A member the wire cannot carry
        is left out where the standard makes it optional, and named as left
        out on the interface the class declares, so a program that writes
        it is told so by name; one the standard requires refuses the whole
        dictionary, since the page would refuse the object without it."""
        if name in self._dict_fields:
            return self._dict_fields[name]
        chain = self.dict_chain(name)
        fields = []
        out = []
        bad = None
        if chain is None:
            bad = ("?", "dictionary this parse has not seen")
        else:
            for d in reversed(chain):
                for fname, ty, required, default in d.fields:
                    k = ty.kind_in(self)
                    if k not in ("bool", "num", "str", "obj") or ty.nullable and k in ("bool", "num"):
                        if required:
                            bad = bad or (fname, str(ty))
                        else:
                            out.append((fname, str(ty)))
                        continue
                    fields.append((fname, ty, required, default))
        self._dict_bad[name] = bad
        self._dict_out[name] = out
        self._dict_fields[name] = None if bad else fields
        return self._dict_fields[name]

    def dict_bad_field(self, name):
        self.dict_fields(name)
        return self._dict_bad[name]

    def dict_left_out(self, name):
        self.dict_fields(name)
        return self._dict_out[name]

    def members(self, iface):
        """The members of one interface, its mixins included and its base's
        left to the class that extends it, and its constructor where the
        declaration carries one."""
        out = []
        seen = set()
        for name in [iface] + self.includes.get(iface, []):
            if name not in self.bodies:
                if name in ABSENT_MIXINS:
                    continue
                sys.exit(f"{iface} includes {name}, which is not in the WebIDL under {IDL} and not named absent")
            for stmt, gates in self.bodies.get(name, []):
                for m in self.member(iface, stmt, gates):
                    # The same member declared in the interface and again in
                    # a mixin or a partial is one member; a second with other
                    # arguments is an overload and stays.
                    sig = (m.kind, m.name, tuple((str(p.ty), p.optional, p.variadic) for p in m.params))
                    if sig in seen:
                        continue
                    seen.add(sig)
                    out.append(m)
        for args, gates in self.ctors.get(iface, []):
            out.append(self.ctor(iface, args, self.gate_of(gates)))
        return out

    def gate_of(self, attrs):
        for a in attrs:
            key, _, value = a.partition("=")
            key = key.strip()
            if key in GATED and GATED[key] and value.strip().strip('"') not in UNGATED:
                return GATED[key]
        return None

    def ctor(self, iface, args, gate):
        params, bad = self.params(args)
        why = gate or bad or self.refuse(iface, "new", None, params, "")
        return Member(iface, "ctor", "new", Type(iface), params, [], why)

    def member(self, iface, stmt, decl_gates=()):
        attrs, body = take_ext(stmt)
        body = body.strip()
        if not body:
            return []
        gate = self.gate_of(list(attrs) + list(decl_gates))
        words = body.split()
        head = words[0].split("<")[0]
        second = words[1].split("<")[0] if len(words) > 1 else ""
        if head in ("iterable", "maplike", "setlike") or (
            head in ("async", "readonly") and second in ("iterable", "maplike", "setlike")
        ):
            self.indexers += 1
            m = re.match(r"^(?:async\s+|readonly\s+)?iterable\s*<(.*)>$", body, flags=re.S)
            if m and head == "iterable" and len(split_top(m.group(1), ",")) == 1:
                self.indexed.setdefault(iface, parse_type(m.group(1)))
            return []
        if words[0] == "const":
            m = re.match(r"^const\s+(.+?)\s+([A-Za-z_][A-Za-z0-9_]*)\s*=\s*(.+)$", body, flags=re.S)
            if not m:
                self.unread.append((iface, stmt))
                return []
            return [Member(iface, "const", m.group(2), parse_type(m.group(1)), [], attrs, m.group(3).strip())]
        if words[0] in ("getter", "setter", "deleter", "legacycaller"):
            rest = body[len(words[0]):].strip()
            # A special operation with a name is an ordinary member as well;
            # one without is the indexing a class here has no spelling for.
            # An indexed getter named `item` is what the iterator below reads
            # through, `list[i]` having no spelling on a class here either.
            m = re.match(r"^(.+?)\s+([A-Za-z_][A-Za-z0-9_]*)\s*\((.*)\)$", rest, flags=re.S)
            if not m or m.group(2) in TYPE_WORDS:
                self.indexers += 1
                anon = re.match(r"^(.+?)\s*\(\s*unsigned long\s+([A-Za-z_][A-Za-z0-9_]*)\s*\)$", rest, flags=re.S)
                if words[0] == "getter" and anon:
                    ty = parse_type(anon.group(1))
                    self.indexed.setdefault(iface, ty)
                    return [Member(iface, "op", "indexed", ty, [Param(anon.group(2), Type("unsigned long"))],
                                   attrs, gate or self.refuse(iface, "indexed", ty, [], "result"), indexed=True)]
                return []
            if words[0] == "getter" and m.group(2) == "item" and "unsigned long" in m.group(3):
                self.indexed.setdefault(iface, parse_type(m.group(1)))
            body = rest
        if body.startswith("stringifier"):
            rest = body[len("stringifier"):].strip()
            out = [Member(iface, "op", "toString", Type("DOMString"), [], attrs, gate)]
            if rest.startswith("attribute") or rest.startswith("readonly"):
                out.extend(self.member(iface, rest, decl_gates))
            return out
        if body.startswith("constructor"):
            m = re.match(r"^constructor\s*\((.*)\)$", body, flags=re.S)
            if not m:
                self.unread.append((iface, stmt))
                return []
            return [self.ctor(iface, m.group(1), gate)]
        static = body.startswith("static ")
        if static:
            body = body[len("static "):].strip()
        if body.startswith("inherit "):
            body = body[len("inherit "):].strip()
        m = re.match(r"^(readonly\s+)?attribute\s+(.+?)\s+([A-Za-z_][A-Za-z0-9_]*)$", body, flags=re.S)
        if m:
            readonly, ty, name = m.group(1), parse_type(m.group(2)), m.group(3)
            if static:
                why = gate or "a static, which this binding does not build yet"
                return [Member(iface, "static", name, ty, [], attrs, why)]
            why = gate or self.refuse(iface, name, ty, [], "result")
            out = [Member(iface, "attr", name, ty, [], attrs, why)]
            if not readonly:
                p = Param("value", ty)
                why_set = gate or DENY.get((iface, name)) or self.refuse(iface, name, None, [p], "")
                out.append(Member(iface, "attr-set", name, None, [p], attrs, why_set))
            return out
        m = re.match(r"^(.+?)\s+([A-Za-z_][A-Za-z0-9_]*)\s*\((.*)\)$", body, flags=re.S)
        if m:
            ty, name, args = parse_type(m.group(1)), m.group(2), m.group(3)
            params, bad = self.params(args)
            if static:
                why = gate or "a static, which this binding does not build yet"
                return [Member(iface, "static", name, ty, params, attrs, why)]
            why = gate or bad or self.refuse(iface, name, ty, params, "result")
            return [Member(iface, "op", name, ty, params, attrs, why)]
        self.unread.append((iface, stmt))
        return []

    def params(self, args):
        out = []
        if not args.strip():
            return out, None
        for arg in split_top(args, ","):
            _, arg = take_ext(arg)
            arg = arg.strip()
            optional = arg.startswith("optional ")
            if optional:
                arg = arg[len("optional "):].strip()
            default = None
            if "=" in arg:
                arg, default = [s.strip() for s in arg.split("=", 1)]
            m = re.match(r"^(.+?)(\.\.\.)?\s+([A-Za-z_][A-Za-z0-9_]*)$", arg, flags=re.S)
            if not m:
                return out, f"an argument this generator cannot read: `{arg}`"
            ty = parse_type(m.group(1))
            out.append(Param(m.group(3), ty, optional, default, bool(m.group(2))))
        return out, None

    def refuse(self, iface, name, ret, params, where):
        if (iface, name) in DENY:
            return DENY[(iface, name)]
        if ret is not None and ret.kind(self) is None:
            return ret.why(self, "result")
        for p in params:
            if p.optional or p.variadic or staged_item(self, p) is not None:
                # Refused at the variant that would carry it, so the
                # required prefix is still built.
                continue
            k = p.ty.kind_in(self)
            if k in (None, "void") or k.startswith("seq_") or k.startswith("promise_"):
                return p.ty.why(self, "argument")
        return None


def staged_item(idl, p):
    """The item type a parameter is staged by, where it is one the program
    stages item by item: a variadic tail, or a `sequence<T>` in any
    position. None for an ordinary parameter."""
    ty = p.ty.resolved(idl)
    if p.variadic:
        return ty
    if ty.idl in ("sequence", "FrozenArray") and len(ty.args) == 1 and not ty.nullable:
        return ty.args[0]
    return None


def take_ext(stmt):
    """The extended attributes in front of a statement, and the rest."""
    attrs = []
    stmt = stmt.strip()
    while True:
        m = EXT.match(stmt)
        if not m:
            return attrs, stmt
        attrs.extend(split_top(m.group(1), ","))
        stmt = stmt[m.end():]


# -------------------------------------------------------------- the variants


def variants_of(idl, m):
    """The arities one member is called at. Each optional trailing argument
    is one more arity, with WebIDL's own rule that an argument left out is
    absent rather than a default this side supplies. A variadic tail or a
    `sequence<T>` argument is staged item by item and is not an arity of
    its own: the list the program staged is the argument, empty where the
    standard made it optional and the program left it out."""
    if m.kind == "const":
        return []
    if m.kind in ("attr", "attr-set"):
        return [Variant(m, m.params, "", why=m.why)]
    if m.why and m.kind not in ("op", "ctor") or m.why and "argument" not in m.why and "cannot read" not in m.why:
        return [Variant(m, [p for p in m.params if not p.optional and not p.variadic], "", why=m.why)]
    staged = [p for p in m.params if staged_item(idl, p) is not None]
    req = [p for p in m.params if not p.optional and not p.variadic and p not in staged]
    opts = [p for p in m.params if p.optional and p not in staged]
    if m.why:
        return [Variant(m, req, "", why=m.why)]
    if len(staged) > 1:
        return [Variant(m, req, "", why="two sequence arguments, where the list the page stages holds one")]
    sp = staged[0] if staged else None
    narrowed = None
    why = None
    at = 0
    if sp is not None:
        ok, dropped = staged_item(idl, sp).union_alts(idl)
        if not ok:
            why = staged_item(idl, sp).why(idl, "variadic argument" if sp.variadic else "argument")
        elif dropped:
            narrowed = (sp.name, dropped)
        at = m.params.index(sp)
        if sp.variadic:
            return [Variant(m, req + opts, "", staged=sp, staged_at=len(req + opts), narrowed=narrowed, why=why)]

    def variant(params, suffix, why):
        pos = sum(1 for p in params if m.params.index(p) < at) if sp is not None else None
        return Variant(m, params, suffix, staged=sp, staged_at=pos, narrowed=narrowed, why=why)

    out = [variant(req, "", why)]
    stopped = why
    for i, p in enumerate(opts):
        k = p.ty.kind_in(idl)
        params = req + opts[: i + 1]
        suffix = "".join(cap(q.idl_name) for q in opts[: i + 1])
        if stopped is None and (k in (None, "void") or k.startswith("seq_") or k.startswith("promise_")):
            stopped = p.ty.why(idl, "argument")
        out.append(variant(params, suffix, stopped))
    return out


def name_variants(idl, members):
    """Every variant of every member, with the names settled: the first
    arity of the first member under a name is the bare one, and every other
    carries the names of the arguments that set it apart."""
    out = []
    by_name = {}
    for m in members:
        if m.kind == "const":
            continue
        by_name.setdefault((m.iface, m.kind if m.kind in ("attr", "attr-set") else "op", m.name), []).append(m)
    for key, ms in by_name.items():
        bare = None
        taken = set()
        for j, m in enumerate(ms):
            for v in variants_of(idl, m):
                if bare is None:
                    bare = v
                    v.suffix = ""
                elif v is not bare and m.kind in ("op", "ctor", "static"):
                    extra = v.params[len(bare.params):] if j else v.params[len(bare.params):]
                    suffix = "".join(cap(p.idl_name) for p in extra) if extra else "".join(cap(p.idl_name) for p in v.params)
                    if not suffix or suffix in taken:
                        suffix = f"{suffix}{len(v.params)}"
                    v.suffix = suffix
                if v.suffix in taken and v is not bare:
                    sys.exit(f"two variants of {m.iface}.{m.name} are both called {v.fn}")
                taken.add(v.suffix)
                out.append(v)
    return out


# ------------------------------------------------------------------ the wire

# One argument on the wire. A handle crosses as its index, a string as its
# bytes and their length, a number as itself; a dictionary crosses as one
# slot per member with an absence value per kind: NaN for a number, -1 for a
# boolean, a null string, a null handle.


class Slot:
    def __init__(self, name, kind, ty, absent=False, field=None):
        self.name = name
        self.kind = kind          # "bool", "num", "str", "obj", "tri", "dnum", "cb"
        self.ty = ty
        self.field = field        # the dictionary member this carries, or None

    @property
    def nullable(self):
        return self.ty.nullable or self.field is not None

    def c_decl(self):
        if self.kind == "str":
            return f"TsString *{self.name}"
        if self.kind == "obj":
            return f"TsJsValue *{self.name}"
        if self.kind == "cb":
            return f"void *{self.name}"
        if self.kind in ("tri", "bool"):
            return f"int32_t {self.name}"
        if self.kind == "dnum":
            return f"double {self.name}"
        return f"{SCALARS[self.ty.idl][1]} {self.name}"

    def c_call(self):
        n = self.name
        if self.kind == "str":
            if self.nullable:
                return f"(void *){n} == tsi_null || !{n} ? NULL : tsi_bytes({n}), (void *){n} == tsi_null || !{n} ? -1 : (int32_t){n}->len"
            return f"tsi_bytes({n}), (int32_t){n}->len"
        if self.kind == "obj":
            return f"tsi_js_idx({n})"
        if self.kind == "cb":
            return f"tsi_dom_listener_new({n})"
        return n

    def h_decl(self):
        if self.kind == "str":
            return f"const char *{self.name}, int32_t {self.name}_len"
        if self.kind in ("obj", "cb", "tri", "bool"):
            return f"int32_t {self.name}"
        if self.kind == "dnum":
            return f"double {self.name}"
        return f"{SCALARS[self.ty.idl][1]} {self.name}"

    def rt(self):
        if self.kind in ("str", "obj", "cb"):
            return "ptr"
        if self.kind in ("tri", "bool"):
            return "i32"
        if self.kind == "dnum":
            return "double"
        return "i32" if SCALARS[self.ty.idl][1] == "int32_t" else "double"

    def api(self):
        if self.kind == "str":
            return "(Null<Str>)" if self.nullable else "Str"
        if self.kind == "obj":
            return "(Null<JsValue>)" if self.nullable else "JsValue"
        if self.kind == "cb":
            return "(Fn([JsValue], JsValue) -> Void)"
        if self.kind == "bool":
            return "Bool"
        return "Num"

    def js_args(self):
        return [self.name, f"{self.name}_len"] if self.kind == "str" else [self.name]

    def js_expr(self):
        n = self.name
        if self.field is not None:
            if self.kind == "str":
                return f"sd({n}, {n}_len)"
            if self.kind == "obj":
                return f"ho({n})"
            if self.kind == "tri":
                return f"tri({n})"
            return f"num({n})"
        if self.kind == "str":
            return f"s({n}, {n}_len)"
        if self.kind == "obj":
            return f"h({n})"
        if self.kind == "cb":
            return f"cb({n})"
        if self.kind == "bool":
            return f"!!{n}"
        return n


def slots_of(idl, params):
    out = []
    for p in params:
        k = p.ty.kind_in(idl)
        if k == "dict":
            for fname, fty, _required, _default in idl.dict_fields(p.ty.resolved(idl).idl):
                fk = fty.kind_in(idl)
                kind = {"bool": "tri", "num": "dnum", "str": "str", "obj": "obj"}[fk]
                out.append(Slot(f"{p.name}_{fname}", kind, fty, field=(p, fname)))
        else:
            out.append(Slot(p.name, k, p.ty))
    return out


def ret_kind(idl, v):
    m = v.member
    if m.kind == "attr-set":
        return "void"
    return m.ret.kind(idl) if m.ret is not None else "void"


def c_ret(kind, ty):
    if kind == "void":
        return "void"
    if kind == "bool":
        return "int32_t"
    if kind == "num":
        return "double"
    if kind == "str":
        return "TsString *"
    if kind == "obj":
        return "TsJsValue *"
    if kind.startswith("seq_"):
        return "TsArray *"
    return "TsPromise *"


def api_ret(kind, ty):
    return {
        "void": "Void", "bool": "Bool", "num": "Num",
        "str": "(Null<Str>)" if ty is not None and ty.nullable else "Str",
        "obj": "(Null<JsValue>)" if ty is not None and ty.nullable else "JsValue",
        "seq_str": "([Str])", "seq_obj": "([JsValue])",
        "promise_void": "(Promise<Void>)", "promise_str": "(Promise<Str>)",
        "promise_obj": "(Promise<JsValue>)", "promise_num": "(Promise<Num>)",
    }[kind]


# --------------------------------------------------------------- the writing

# The members `runtime/dom.c` writes by hand, in every half: what they take
# is a closure or a staged list, neither of which the generated wire carries.
HAND_RT = [
    ('rt("ts_dom_dispose_observer", "void", &["ptr"], Flag::NONE)'),
    ('rt("ts_dom_add_listener", "double", &["ptr", "ptr", "ptr", "i32"], Flag::NONE)'),
    ('rt("ts_dom_remove_listener", "void", &["ptr", "ptr", "double"], Flag::NONE)'),
    ('rt("ts_dom_request_frame", "double", &["ptr", "ptr"], Flag::NONE)'),
    ('rt("ts_dom_cancel_frame", "void", &["ptr", "double"], Flag::NONE)'),
    ('rt("ts_dom_stage_text", "void", &["ptr"], Flag::NONE)'),
    ('rt("ts_dom_stage_node", "void", &["ptr"], Flag::NONE)'),
    ('rt("ts_js_dup", "void", &["ptr"], Flag::NOUNWIND)'),
    ('rt("ts_js_drop", "void", &["ptr"], Flag::NOUNWIND)'),
    ('rt("ts_dom_window", "ptr", &[], Flag::NONE)'),
    ('rt("ts_dom_document", "ptr", &[], Flag::NONE)'),
]

HAND_API = """\
        fn disposeObserver(JsValue) -> Void = Lower::Rt("ts_dom_dispose_observer", &[At(0)]);
        fn addEventListener(JsValue, Str, (Fn(JsValue) -> Void), Bool) -> Num =
            Lower::Rt("ts_dom_add_listener", &[At(0), At(1), At(2), At(3)]);
        fn removeEventListener(JsValue, Str, Num) -> Void =
            Lower::Rt("ts_dom_remove_listener", &[At(0), At(1), At(2)]);
        // A frame callback is a closure this side keeps and a number the
        // page holds, exactly as a listener is, fired once.
        fn requestAnimationFrame(JsValue, (Fn(Num) -> Void)) -> Num =
            Lower::Rt("ts_dom_request_frame", &[At(0), At(1)]);
        fn cancelAnimationFrame(JsValue, Num) -> Void =
            Lower::Rt("ts_dom_cancel_frame", &[At(0), At(1)]);
        // A variadic of nodes and strings, `append(a, "b", c)`, crosses as a
        // list the page keeps between two calls: each item is staged, then
        // the member is called and takes the list. Nothing runs between the
        // stage and the call, the module being one thread.
        fn stageText(Str) -> Void = Lower::Rt("ts_dom_stage_text", &[At(0)]);
        fn stageNode(JsValue) -> Void = Lower::Rt("ts_dom_stage_node", &[At(0)]);
        // The two the page hands over rather than a call answering: a
        // handle has to come from somewhere, and these are where.
        fn window() -> JsValue = Lower::Rt("ts_dom_window", &[]);
        fn document() -> JsValue = Lower::Rt("ts_dom_document", &[]);
"""


def main():
    idl = Idl()
    if not IDL.is_dir():
        sys.exit(f"no WebIDL under {IDL}")
    for path in sorted(IDL.glob("*.webidl")):
        idl.read(path)
    idl.wanted = set(INTERFACES)

    members = []
    for iface in INTERFACES:
        if iface not in idl.bodies:
            sys.exit(f"{iface} is not in the WebIDL under {IDL}")
        base = idl.bases.get(iface)
        if base and base not in idl.wanted:
            sys.exit(f"{iface} extends {base}, which is not in INTERFACES: the class would have no base")
        for m in idl.members(iface):
            if (iface, m.name) in HAND:
                continue
            members.append(m)
    if idl.unread:
        for iface, stmt in idl.unread:
            print(f"cannot read a member of {iface}: `{' '.join(stmt.split())}`", file=sys.stderr)
        sys.exit(1)

    variants = name_variants(idl, members)
    seen_fn = set()
    for v in variants:
        if v.fn in seen_fn:
            sys.exit(f"two members are both called {v.fn}")
        seen_fn.add(v.fn)
    built = [v for v in variants if not v.why]
    refused = [v for v in variants if v.why]
    write_imports(idl, built)
    write_wrappers(idl, built)
    write_rt(idl, built)
    write_api(idl, variants, built, refused)
    write_js(idl, built)
    write_ts(idl, built, variants, [m for m in members if m.kind == "const"])
    ctors_built = sum(1 for v in built if v.member.kind == "ctor")
    ctors = sum(1 for v in refused if v.member.kind == "ctor")
    consts = sum(1 for m in members if m.kind == "const")
    iterated = sum(1 for i in INTERFACES if i in idl.indexed)
    print(
        f"{len(INTERFACES)} interfaces: {len(built)} members built ({ctors_built} constructors), "
        f"{len(refused)} refused by name ({ctors} constructors), {consts} constants, "
        f"{iterated} iterators spelled, {idl.indexers} indexers and iterables not"
    )


def c_names(slots):
    return {"self"} | {name for s in slots for name in (s.name, s.name + "_len")}


def c_local(used, name):
    while name in used:
        name += "_"
    used.add(name)
    return name


def write_imports(idl, built):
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
        "// The model's own, which no member of the surface writes: the page",
        "// forgetting a handle nobody holds, the two halves of a listener and of",
        "// a frame callback, and the list a variadic call is staged into.",
        'TS_DOM_IMPORT("js_drop") void tsi_web_js_drop(int32_t idx);',
        'TS_DOM_IMPORT("window") int32_t tsi_web_dom_window(int32_t *error);',
        'TS_DOM_IMPORT("document") int32_t tsi_web_dom_document(int32_t *error);',
        'TS_DOM_IMPORT("dom_listen") void tsi_web_dom_listen(int32_t target, const char *type, int32_t type_len,',
        "                                                    int32_t id, int32_t once, int32_t *error);",
        'TS_DOM_IMPORT("dom_unlisten") void tsi_web_dom_unlisten(int32_t target, const char *type, int32_t type_len,',
        "                                                        int32_t id, int32_t *error);",
        'TS_DOM_IMPORT("dom_raf") void tsi_web_dom_raf(int32_t id, int32_t *error);',
        'TS_DOM_IMPORT("dom_raf_cancel") void tsi_web_dom_raf_cancel(int32_t id, int32_t *error);',
        'TS_DOM_IMPORT("dom_stage_text") void tsi_web_dom_stage_text(const char *text, int32_t len, int32_t *error);',
        'TS_DOM_IMPORT("dom_stage_node") void tsi_web_dom_stage_node(int32_t idx, int32_t *error);',
        'TS_DOM_IMPORT("dom_dispose_observer") void tsi_web_dom_dispose_observer(int32_t idx, int32_t *error);',
        "",
        "// An observer's callback, kept as a listener is: `runtime/dom.c` holds",
        "// the closure and answers the number the page fires it by.",
        "int32_t tsi_dom_listener_new(void *closure);",
        "void tsi_web_dom_forget(int32_t id);",
        "",
    ]
    for v in built:
        args = ["int32_t self"] if v.has_self else []
        slots = slots_of(idl, v.params)
        args.extend(s.h_decl() for s in slots)
        args.append(f"int32_t *{c_local(c_names(slots), 'tsi_error')}")
        kind = ret_kind(idl, v)
        # A string answered comes back as its length in the room, a handle as
        # its index, a sequence as its length in the room, a promise as its
        # number: all an `int32_t` on the wire.
        if kind == "void":
            ret = "void"
        elif kind == "num":
            ret = SCALARS[v.member.ret.idl][1]
        else:
            ret = "int32_t"
        lines.append(f'TS_DOM_IMPORT("{v.key}") {ret} tsi_dom_{v.key}({", ".join(args) or "void"});')
    (HERE / "dom.h").write_text("\n".join(lines) + "\n")


def write_wrappers(idl, built):
    lines = [
        "// The DOM's wrappers, one per member.",
        "//",
        "// Generated by `runtime/browser/genidl.py`; edit the generator, never",
        "// this. What each does is the marshalling `runtime/dom.c` describes: a",
        "// handle crosses as its index, a string as its bytes, and a string, a",
        "// sequence or a promise answered comes back through the room or by",
        "// number.",
        "",
        '#include "dom.h"',
        "",
        '#include "text.h"',
        "",
    ]
    for v in built:
        slots = slots_of(idl, v.params)
        used = c_names(slots)
        error = c_local(used, "tsi_error")
        result = c_local(used, "tsi_result")
        ids = {s.name: c_local(used, s.name + "_id") for s in slots if s.kind == "cb"}
        decl = ", ".join((["TsJsValue *self"] if v.has_self else []) + [s.c_decl() for s in slots]) or "void"
        call = ", ".join((["tsi_js_idx(self)"] if v.has_self else []) +
                         [ids[s.name] if s.kind == "cb" else s.c_call() for s in slots] + [f"&{error}"])
        kind = ret_kind(idl, v)
        inner = f"tsi_dom_{v.key}({call})"
        lines.append(f"{c_ret(kind, v.member.ret)}{'' if c_ret(kind, v.member.ret).endswith('*') else ' '}{v.helper}({decl}) {{")
        lines.append(f"  int32_t {error} = 0;")
        for s in slots:
            if s.kind == "cb":
                lines.append(f"  int32_t {ids[s.name]} = tsi_dom_listener_new({s.name});")
        if kind == "void":
            lines.append(f"  {inner};")
        else:
            result_ty = SCALARS[v.member.ret.idl][1] if kind == "num" else "int32_t"
            lines.append(f"  {result_ty} {result} = {inner};")
        callbacks = [s for s in slots if s.kind == "cb"]
        if callbacks:
            names = ", ".join(ids[s.name] for s in callbacks)
            held = c_local(used, "tsi_callbacks")
            lines.append(f"  int32_t {held}[] = {{{names}}};")
            lines.append(f"  tsi_js_check_callbacks({error}, {held}, {len(callbacks)});")
        else:
            lines.append(f"  tsi_js_check({error});")
        inner = result
        if kind == "str":
            lines.append(f"  return tsi_js_string({inner});")
        elif kind == "obj":
            lines.append(f"  return tsi_js_wrap({inner});")
        elif kind == "seq_str":
            lines.append(f"  return tsi_js_str_array({inner});")
        elif kind == "seq_obj":
            lines.append(f"  return tsi_js_value_array({inner});")
        elif kind.startswith("promise_"):
            which = {"promise_void": "TS_JSP_VOID", "promise_str": "TS_JSP_STR",
                     "promise_obj": "TS_JSP_OBJ", "promise_num": "TS_JSP_NUM"}[kind]
            lines.append(f"  return tsi_js_promise({inner}, {which});")
        elif kind == "void":
            pass
        elif kind == "bool":
            lines.append(f"  return {inner};")
        else:
            lines.append(f"  return (double){inner};")
        lines.append("}")
        lines.append("")
    (ROOT / "runtime" / "dom_api.c").write_text("\n".join(lines) + "\n")


def write_rt(idl, built):
    lines = [
        "//! The DOM's helpers, which are `runtime/dom_api.c`'s.",
        "//!",
        "//! Generated by `runtime/browser/genidl.py`; edit the generator, never",
        "//! this. `just abi` is what holds this against the C.",
        "",
        "use super::{Flag, Rt, rt};",
        "",
        "pub(super) static MEMBERS: &[Rt] = &[",
    ]
    for row in HAND_RT:
        lines.append(f"    {row},")
    for v in built:
        args = (["ptr"] if v.has_self else []) + [s.rt() for s in slots_of(idl, v.params)]
        kind = ret_kind(idl, v)
        ret = {"void": "void", "bool": "i32", "num": "double"}.get(kind, "ptr")
        spelled = ", ".join(f'"{a}"' for a in args)
        lines.append(f'    rt("{v.helper}", "{ret}", &[{spelled}], Flag::NONE),')
    lines.append("];")
    (ROOT / "crates/ferrits/src/rt/dom.rs").write_text("\n".join(lines) + "\n")


def write_api(idl, variants, built, refused):
    lines = [
        "//! `ferrits:dom/raw`: the Web platform's own interfaces, as calls over a",
        "//! handle.",
        "//!",
        "//! Generated by `runtime/browser/genidl.py` from the WebIDL under",
        "//! `runtime/browser/webidl/`; edit the generator, never this. The same",
        "//! parse writes `crates/ferrits/src/rt/dom.rs`, `runtime/dom_api.c` and the",
        "//! page's side of every import, so a member, its helper and the page",
        "//! agree about arity by construction.",
        "//!",
        "//! This is the table, and it takes what a table can spell: a `JsValue`,",
        "//! a string, a number, a boolean, an array of either handle or string,",
        "//! and a promise of one. What a program is meant to write against is",
        "//! `ferrits:dom`, the classes in `lib/@ferrits/dom/`, where an `Element` is",
        "//! a class holding one of these handles. A member is one line per arity",
        "//! it is called at, named by the arguments that set it apart, and a",
        "//! dictionary argument is one line per member of it.",
        f"//!",
        f"//! {len(INTERFACES)} interfaces, {len(built)} members built, {len(refused)} declared and refused by",
        f"//! name, {idl.indexers} indexers and iterables with no spelling here.",
        "",
        "use super::*;",
        "",
        "members! {",
        '    "ferrits:dom/raw" {',
        HAND_API.rstrip("\n"),
    ]
    for v in variants:
        slots = slots_of(idl, v.params) if not v.why else []
        params = (["JsValue"] if v.has_self else []) + [s.api() for s in slots]
        if v.why:
            # A refused member is spelled with what can be spelled of it and
            # `_` where the signature has nothing true to say.
            params = (["JsValue"] if v.has_self else []) + ["_" for _ in v.params]
        kind = ret_kind(idl, v) if not v.why else None
        ret = api_ret(kind, v.member.ret) if kind else "_"
        lines.append("")
        if v.why:
            lines.append(f"        // {v.why}")
            lines.append(f"        fn {v.fn}({', '.join(params)}) -> {ret} = Lower::Todo;")
            continue
        at = ", ".join(f"At({i})" for i in range(len(params)))
        lines.append(f"        fn {v.fn}({', '.join(params)}) -> {ret} =")
        lines.append(f'            Lower::Rt("{v.helper}", &[{at}]);')
    lines.append("    }")
    lines.append("}")
    (ROOT / "crates/ferrits/src/api/dom.rs").write_text("\n".join(lines) + "\n")


def write_js(idl, built):
    lines = [
        "// The page's side of the DOM's imports, one per member.",
        "//",
        "// Generated by `runtime/browser/genidl.py`; edit the generator, never",
        "// this. `ferrits.js` loads this only where the module imports it, which",
        "// is a program that reaches `ferrits:dom` and no other.",
        "",
        "export function imports(host) {",
        "  const h = (idx) => host.value(idx);",
        "  const s = (ptr, len) => (len < 0 ? null : host.text(ptr, len));",
        "  const put = (v) => host.hold(v);",
        "  const out = (v) => host.give(v);",
        "  // A dictionary crosses as one argument per member, each with an",
        "  // absence value: NaN for a number, -1 for a boolean, a null string, a",
        "  // null handle. `d` rebuilds the object the standard's own method takes.",
        "  const num = (x) => (Number.isNaN(x) ? undefined : x);",
        "  const tri = (x) => (x < 0 ? undefined : !!x);",
        "  const sd = (ptr, len) => (len < 0 ? undefined : host.text(ptr, len));",
        "  const ho = (idx) => (idx === 0 ? undefined : host.value(idx));",
        "  const d = (pairs) => Object.fromEntries(pairs.filter(([, v]) => v !== undefined));",
        "  const strs = (v) => host.giveStrings(v);",
        "  const objs = (v) => host.giveValues(v);",
        "  const pr = (p, kind) => host.promise(p, kind);",
        "  // An observer's callback: a number the module keeps a closure under,",
        "  // fired with the entries and the observer, as a listener is with an event.",
        "  const cb = (id) => (list, obj) => host.notify(id, list, obj);",
        "  return {",
        "    js_drop: (idx) => host.release(idx),",
        "    dom_listen: (target, type, len, id, once) => host.listen(target, s(type, len), id, once),",
        "    dom_unlisten: (target, type, len, id) => host.unlisten(target, s(type, len), id),",
        "    dom_raf: (id) => host.frame(id),",
        "    dom_raf_cancel: (id) => host.cancelFrame(id),",
        "    dom_stage_text: (ptr, len) => host.staged.push(host.text(ptr, len)),",
        "    dom_stage_node: (idx) => host.staged.push(h(idx)),",
        "    dom_dispose_observer: (idx) => host.disposeObserver(idx),",
        "    window: () => put(globalThis.window),",
        "    document: () => put(globalThis.document),",
    ]
    for v in built:
        args = ["self"] if v.has_self else []
        js = []
        slots = slots_of(idl, v.params)
        i = 0
        while i < len(slots):
            s_ = slots[i]
            if s_.field is not None:
                p = s_.field[0]
                pairs = []
                while i < len(slots) and slots[i].field is not None and slots[i].field[0] is p:
                    args.extend(slots[i].js_args())
                    pairs.append(f'["{slots[i].field[1]}", {slots[i].js_expr()}]')
                    i += 1
                js.append(f"d([{', '.join(pairs)}])")
                continue
            args.extend(s_.js_args())
            js.append(s_.js_expr())
            i += 1
        if v.staged is not None:
            # The list the program staged, spread where the standard's
            # argument is variadic and passed whole where it is a sequence.
            js.insert(v.staged_at, "...host.takeStaged()" if v.staged.variadic else "host.takeStaged()")
        call = ", ".join(js)
        m = v.member
        if m.kind == "attr":
            body = f"h(self).{m.name}"
        elif m.kind == "attr-set":
            body = f"h(self).{m.name} = {call}"
        elif m.kind == "ctor":
            body = f"new {m.iface}({call})"
            callback = next((s for s in slots if s.kind == "cb"), None)
            if callback is not None:
                body = f"host.observer(() => {body}, {callback.name})"
        elif m.indexed:
            body = f"h(self)[{call}]"
        elif m.name == "toString" and not v.params:
            body = "String(h(self))"
        else:
            body = f"h(self).{m.name}({call})"
        kind = ret_kind(idl, v)
        if kind == "str":
            body = f"out({body})"
        elif kind == "obj":
            body = f"put({body})"
        elif kind == "bool":
            body = f"({body}) ? 1 : 0"
        elif kind == "seq_str":
            body = f"strs({body})"
        elif kind == "seq_obj":
            body = f"objs({body})"
        elif kind.startswith("promise_"):
            body = f'pr({body}, "{kind[len("promise_"):]}")'
        lines.append(f'    {v.key}: ({", ".join(args)}) => {body},')
    lines.append("  };")
    lines.append("}")
    (HERE / "dom.js").write_text("\n".join(lines) + "\n")


# ------------------------------------------------------------- the classes


def ts_type(idl, ty, used_enums):
    """A TypeScript type for a parameter or a dictionary member."""
    k = ty.kind_in(idl)
    r = ty.resolved(idl)
    if k == "str":
        if r.idl in idl.enums:
            used_enums.add(r.idl)
            base = r.idl
        else:
            base = "string"
        return f"{base} | null" if ty.nullable else base
    if k == "obj":
        base = " | ".join(a.idl for a in r.args) if r.idl == "union" else r.idl
        return f"{base} | null" if ty.nullable else base
    if k == "bool":
        return "boolean"
    if k == "num":
        return "number"
    if k == "dict":
        return r.idl
    if k == "cb":
        entry, observer = ty.callback_shape(idl)
        return f"(entries: {entry}[], observer: {observer}) => void"
    raise AssertionError(str(ty))


def ts_item_type(idl, ty, used_enums):
    """The TypeScript type of one staged item: the alternatives the wire
    carries, which for a `BlobPart` is `string | Blob`."""
    ok, _dropped = ty.union_alts(idl)
    return " | ".join(ts_type(idl, a, used_enums) for a in ok)


def ts_stage_lines(idl, p, expr, indent):
    """The statements that stage every item of `expr`, a string as text and
    a handle as a node, before the call that takes the list."""
    ok, _dropped = staged_item(idl, p).union_alts(idl)
    kinds = {a.kind(idl) for a in ok}
    lines = [f"{indent}for (const it of {expr}) {{"]
    if kinds == {"str"}:
        lines.append(f"{indent}  raw.stageText(it);")
    elif kinds == {"obj"}:
        lines.append(f"{indent}  raw.stageNode(it.raw);")
    else:
        lines.append(f'{indent}  if (typeof it === "string") raw.stageText(it);')
        lines.append(f"{indent}  else raw.stageNode(it.raw);")
    lines.append(f"{indent}}}")
    return lines


def ts_ret(idl, ty):
    """A TypeScript type for a result. An enum comes back as a string: the
    literal union is what a program may pass, and what comes back is what
    the page said."""
    k = ty.kind(idl) if ty is not None else "void"
    if k == "str":
        return "string | null" if ty.nullable else "string"
    if k == "obj":
        return f"{ty.idl} | null" if ty.nullable else ty.idl
    if k == "bool":
        return "boolean"
    if k == "num":
        return "number"
    if k == "void":
        return "void"
    if k == "seq_str":
        return "string[]"
    if k == "seq_obj":
        return f"{ty.args[0].idl}[]"
    if k == "promise_void":
        return "Promise<void>"
    if k == "promise_str":
        return "Promise<string>"
    if k == "promise_num":
        return "Promise<number>"
    if k == "promise_obj":
        return f"Promise<{ty.args[0].idl}>"
    raise AssertionError(str(ty))


def ts_args(idl, v, names=None):
    """What the class passes to the raw call for each parameter, flattened
    the way the wire is. `names` renames the parameters, which the
    overload implementations do."""
    out = []
    for i, p in enumerate(v.params):
        n = names[i] if names else p.name
        k = p.ty.kind_in(idl)
        if k == "obj":
            out.append(f"{n}?.raw ?? null" if p.ty.nullable else f"{n}.raw")
        elif k == "dict":
            for fname, fty, _required, _default in idl.dict_fields(p.ty.resolved(idl).idl):
                fk = fty.kind_in(idl)
                if fk == "num":
                    out.append(f"{n}.{fname} ?? NaN")
                elif fk == "bool":
                    out.append(f"{n}.{fname} === undefined ? -1 : {n}.{fname} ? 1 : 0")
                elif fk == "str":
                    out.append(f"{n}.{fname} ?? null")
                else:
                    out.append(f"{n}.{fname}?.raw ?? null")
        elif k == "cb":
            entry, observer = p.ty.callback_shape(idl)
            out.append(f"(hs: JsHandle[], o: JsHandle) => {n}(hs.map((h: JsHandle) => new {entry}(h)), new {observer}(o))")
        else:
            out.append(n)
    return out


def ts_wrap(idl, ty, expr):
    """The result of a raw call as what the class answers."""
    k = ty.kind(idl) if ty is not None else "void"
    if k == "obj":
        return f"wrap{ty.idl}({expr})" if ty.nullable else f"new {ty.idl}({expr})"
    if k == "seq_obj":
        return f"{expr}.map((h: JsHandle) => new {ty.args[0].idl}(h))"
    if k == "promise_obj":
        return f"{expr}.then((h: JsHandle) => new {ty.args[0].idl}(h))"
    return expr


def ts_call(idl, v, args_override=None):
    args = args_override if args_override is not None else ts_args(idl, v)
    recv = ["this.raw"] if v.has_self else []
    return f"raw.{v.fn}({', '.join(recv + args)})"


def root_of(idl, iface):
    while idl.bases.get(iface) in idl.wanted:
        iface = idl.bases[iface]
    return iface


def method_lines(idl, name, vs, used_enums):
    """One method from every built arity of every member under one name.
    A single member with optional arguments is one signature with `?`
    parameters and a chain that picks the arity by what was passed; a name
    with more than one member behind it is the standard's overloads,
    declared one each, with an implementation that tells them apart by
    count and by `typeof`."""
    lines = []
    by_member = {}
    for v in vs:
        by_member.setdefault(id(v.member), []).append(v)
    members = list(by_member.values())
    ret_ty = vs[0].member.ret
    ret = ts_ret(idl, ret_ty)
    lines.extend(narrowed_lines(vs))
    if len(members) == 1:
        arities = sorted(vs, key=lambda v: len(v.params))
        full = arities[-1]
        sig = signature(idl, full, len(arities[0].params), used_enums)
        lines.append(f"  {name}({', '.join(sig)}): {ret} {{")
        lines.extend(stage_lines(idl, full, full.staged.name if full.staged else None, "    "))
        for v in arities[:-1]:
            nxt = full.params[len(v.params)].name
            call = ts_wrap(idl, ret_ty, ts_call(idl, v))
            lines.append(f"    if ({nxt} === undefined) {{ {'return ' if ret != 'void' else ''}{call}; {'' if ret != 'void' else 'return; '}}}")
        call = ts_wrap(idl, ret_ty, ts_call(idl, full))
        lines.append(f"    {'return ' if ret != 'void' else ''}{call};")
        lines.append("  }")
        return lines
    # Overloads. One declaration per arity built, then the implementation.
    all_vs = sorted(vs, key=lambda v: (len(v.params), vs.index(v)))
    if any(v.staged is not None for v in all_vs):
        sys.exit(f"an overload of {name} stages a list, which the implementation cannot tell from the others")
    for v in all_vs:
        sig = [f"{p.name}: {ts_type(idl, p.ty, used_enums)}" for p in v.params]
        lines.append(f"  {name}({', '.join(sig)}): {ret};")
    width = max(len(v.params) for v in all_vs)
    least = min(len(v.params) for v in all_vs)
    impl = []
    for i in range(width):
        kinds = []
        for v in all_vs:
            if i < len(v.params):
                t = ts_type(idl, v.params[i].ty, used_enums)
                if t not in kinds:
                    kinds.append(t)
        opt = "?" if i >= least else ""
        impl.append(f"a{i}{opt}: {' | '.join(kinds)}")
    lines.append(f"  {name}({', '.join(impl)}): {ret} {{")
    for n in range(width, least - 1, -1):
        cands = [v for v in all_vs if len(v.params) == n]
        if not cands:
            continue
        # Every argument past the fewest is tested, since the implementation
        # takes each as optional and the raw call takes each as required.
        cond = [f"a{i} !== undefined" for i in range(least, n)]
        if len(cands) > 1:
            sys.exit(f"two overloads of {name} take {n} arguments, which this generator cannot tell apart")
        v = cands[0]
        guards = []
        for i, p in enumerate(v.params):
            k = p.ty.kind_in(idl)
            kinds_here = {ts_type(idl, w.params[i].ty, set()) for w in all_vs if i < len(w.params)}
            if len(kinds_here) > 1:
                want = {"num": "number", "str": "string", "bool": "boolean"}.get(k, "object")
                guards.append(f'typeof a{i} === "{want}"')
        args = ts_args(idl, v, [f"a{i}" for i in range(len(v.params))])
        call = ts_wrap(idl, ret_ty, ts_call(idl, v, args))
        test = " && ".join(cond + guards)
        if test:
            lines.append(f"    if ({test}) {{ {'return ' if ret != 'void' else ''}{call}; {'' if ret != 'void' else 'return; '}}}")
        else:
            lines.append(f"    {'return ' if ret != 'void' else ''}{call};")
            break
    else:
        lines.append(f'    throw new TypeError("no overload of `{name}` takes these arguments");')
    lines.append("  }")
    return lines


def signature(idl, full, required, used_enums):
    """The parameters of one member's widest arity, in the standard's own
    order with the staged list among them, `?` past the required ones."""
    sig = []
    params = list(full.params)
    if full.staged is not None:
        params.insert(full.staged_at, full.staged)
    for i, p in enumerate(params):
        if p is full.staged:
            items = ts_item_type(idl, staged_item(idl, p), used_enums)
            items = f"({items})[]" if " | " in items else f"{items}[]"
            if p.variadic:
                sig.append(f"...{p.name}: {items}")
            else:
                sig.append(f"{p.name}{'?' if p.optional else ''}: {items}")
            continue
        before = sum(1 for q in params[:i] if q is not full.staged)
        opt = "?" if before >= required else ""
        sig.append(f"{p.name}{opt}: {ts_type(idl, p.ty, used_enums)}")
    return sig


def stage_lines(idl, v, expr, indent):
    """The staging of a list before the call that takes it, where the
    member has one; an optional list left out is an empty one."""
    if v.staged is None:
        return []
    if v.staged.optional and not v.staged.variadic:
        expr = f"{expr} ?? []"
    return ts_stage_lines(idl, v.staged, expr, indent)


def narrowed_lines(vs):
    """The alternatives of a staged item the wire does not carry, named on
    the method, so a program that reaches for one reads why the type
    refused it."""
    for v in vs:
        if v.narrowed:
            name, dropped = v.narrowed
            return [f"  /// A `{name}` item is one of the alternatives the wire carries; {', '.join(f'`{d}`' for d in dropped)} "
                    f"{'is' if len(dropped) == 1 else 'are'} not."]
    return []


def write_ts(idl, built, variants, consts):
    used_enums = set()
    used_dicts = set()
    for v in built:
        for p in v.params:
            if p.ty.kind_in(idl) == "dict":
                used_dicts.add(p.ty.resolved(idl).idl)
    lines = [
        "// The DOM, as the classes the Web platform names.",
        "//",
        "// Generated by `runtime/browser/genidl.py`; edit the generator, never",
        "// this. Each class holds one handle, which is a value the page keeps",
        "// and this side counts, so a program writes `element.textContent` and",
        "// what crosses is an index and a string. `X.from(e)` is how a program",
        "// says the handle it holds as an `Element` is the `X` it knows it to be,",
        "// which is what `as X` says in TypeScript's own `lib.dom`.",
        "",
        'import * as raw from "ferrits:dom/raw";',
        "",
        "/// A value the page holds, which is the type the checker knows by",
        "/// that name: everything below is one of these with the interface's",
        "/// members over it.",
        "export type JsHandle = JsValue;",
        "",
    ]
    body = []
    by_iface = {}
    for v in built:
        by_iface.setdefault(v.member.iface, []).append(v)
    for iface in INTERFACES:
        base = idl.bases.get(iface)
        extends = f" extends {base}" if base in idl.wanted else ""
        root = root_of(idl, iface)
        body.append(f"export class {iface}{extends} {{")
        vs = by_iface.get(iface, [])
        ctors = [v for v in vs if v.member.kind == "ctor"]
        if not extends:
            body.append("  readonly raw: JsHandle;")
        if extends:
            body.append(f"  static from(v: {root}): {iface} {{ return new {iface}(v.raw); }}")
        body.extend(ctor_lines(idl, iface, bool(extends), ctors, used_enums))
        if any(p.ty.kind_in(idl) == "cb" for v in ctors for p in v.params):
            body.append("  [Symbol.dispose](): void { raw.disposeObserver(this.raw); }")
        if iface in idl.indexed:
            body.extend(iterator_lines(idl, iface, vs))
        if iface == "EventTarget":
            body.append("  /// A listener, which is a closure this side keeps and a number the")
            body.append("  /// page holds: a function is not a value a page's table can hold, so")
            body.append("  /// what crosses is that number and what comes back is the event as a")
            body.append("  /// handle. The answer is the number `removeEventListener` takes.")
            body.append("  addEventListener(type: string, listener: (event: Event) => void, once = false): number {")
            body.append("    return raw.addEventListener(this.raw, type, (h: JsHandle) => listener(new Event(h)), once);")
            body.append("  }")
            body.append("  removeEventListener(type: string, id: number): void {")
            body.append("    raw.removeEventListener(this.raw, type, id);")
            body.append("  }")
        if iface == "Window":
            body.append("  /// A frame callback, fired once at the display's next frame with the")
            body.append("  /// page's own timestamp; the answer is what `cancelAnimationFrame` takes.")
            body.append("  requestAnimationFrame(callback: (time: number) => void): number {")
            body.append("    return raw.requestAnimationFrame(this.raw, callback);")
            body.append("  }")
            body.append("  cancelAnimationFrame(handle: number): void { raw.cancelAnimationFrame(this.raw, handle); }")
        for c in consts:
            if c.iface == iface:
                body.append(f"  static readonly {c.name} = {c.why};")
        attrs = [v for v in vs if v.member.kind == "attr"]
        setters = {v.member.name: v for v in vs if v.member.kind == "attr-set"}
        for v in attrs:
            m = v.member
            ret = ts_ret(idl, m.ret)
            body.append(f"  get {m.name}(): {ret} {{ return {ts_wrap(idl, m.ret, ts_call(idl, v))}; }}")
            s = setters.pop(m.name, None)
            if s is not None:
                p = s.params[0]
                body.append(f"  set {m.name}(value: {ts_type(idl, p.ty, used_enums)}) {{ {ts_call(idl, s)}; }}")
        for s in setters.values():
            p = s.params[0]
            body.append(f"  set {s.member.name}(value: {ts_type(idl, p.ty, used_enums)}) {{ {ts_call(idl, s)}; }}")
        ops = {}
        for v in vs:
            if v.member.kind == "op" and not v.member.indexed:
                ops.setdefault(v.member.name, []).append(v)
        for name, group in ops.items():
            if iface == "Document" and name == "createElement":
                body.extend(create_element_lines(idl, group, used_enums))
                continue
            body.extend(method_lines(idl, name, group, used_enums))
        body.append("}")
        body.append("")
    for iface in INTERFACES:
        body.append(f"function wrap{iface}(h: JsHandle | null): {iface} | null {{")
        body.append(f"  return h === null ? null : new {iface}(h);")
        body.append("}")
    body.append("")
    for iface in INTERFACES:
        ctors = [v for v in by_iface.get(iface, []) if v.member.kind == "ctor"]
        if ctors:
            body.extend(make_lines(idl, iface, ctors, used_enums))
            body.append("")
    body.append("/// The page itself, and the document in it. A handle has to come from")
    body.append("/// somewhere, and these two are where: everything else is reached")
    body.append("/// through them.")
    body.append("export const window = new Window(raw.window());")
    body.append("export const document = new Document(raw.document());")
    # The dictionaries and enums the classes above name, written after the
    # classes have said which they use.
    for name in sorted(used_dicts):
        for fname, fty in idl.dict_left_out(name):
            article = "an" if fty[0].lower() in "aeiou" else "a"
            lines.append(f"/// `{fname}` is {article} `{fty}`, which the wire does not carry, so it is not")
            lines.append("/// declared: a program that writes it is told so by name.")
        lines.append(f"export interface {name} {{")
        for fname, fty, required, _default in idl.dict_fields(name):
            lines.append(f"  {fname}{'' if required else '?'}: {ts_type(idl, fty, used_enums)};")
        lines.append("}")
        lines.append("")
    for name in sorted(used_enums):
        values = " | ".join(f'"{v}"' for v in idl.enums[name])
        lines.append(f"export type {name} = {values};")
    if used_enums:
        lines.append("")
    (ROOT / "lib/@ferrits/dom/index.ts").write_text("\n".join(lines + body) + "\n")


def create_element_lines(idl, group, used_enums):
    """`createElement`, whose answer is the class the tag names: what
    TypeScript's `lib.dom` declares, and a page's document makes the same
    decision, so the class here is the element's own rather than a view
    over it. The tag is folded to lower case as an HTML document folds it."""
    v = min(group, key=lambda v: len(v.params))
    lines = []
    for tag in sorted(TAGS):
        if TAGS[tag] in idl.wanted:
            lines.append(f'  createElement(tagName: "{tag}"): {TAGS[tag]};')
    lines.append("  createElement(tagName: string): HTMLElement;")
    lines.append("  createElement(tagName: string): HTMLElement {")
    lines.append(f"    const h = {ts_call(idl, v, ['tagName'])};")
    lines.append("    switch (tagName.toLowerCase()) {")
    by_class = {}
    for tag in sorted(TAGS):
        if TAGS[tag] in idl.wanted:
            by_class.setdefault(TAGS[tag], []).append(tag)
    for cls, tags in sorted(by_class.items()):
        cases = " ".join(f'case "{t}":' for t in tags)
        lines.append(f"      {cases} return new {cls}(h);")
    lines.append("      default: return new HTMLElement(h);")
    lines.append("    }")
    lines.append("  }")
    return lines


def ctor_params(idl, full):
    """A constructor's parameters in the standard's order, the staged list
    among them."""
    params = list(full.params)
    if full.staged is not None:
        params.insert(full.staged_at, full.staged)
    return params


def ctor_test(idl, p):
    """The test that tells a construction from the handle constructor by
    its first argument, or None where nothing can: a handle and a
    dictionary with no required member both look like an object."""
    n = p.name
    if staged_item(idl, p) is not None:
        return f"Array.isArray({n})"
    k = p.ty.kind_in(idl)
    if k in ("str", "num", "bool"):
        return f'typeof {n} === "{ {"str": "string", "num": "number", "bool": "boolean"}[k] }"'
    if k == "cb":
        return f'typeof {n} === "function"'
    if k == "dict":
        for fname, _ty, required, _default in idl.dict_fields(p.ty.resolved(idl).idl):
            if required:
                return f'"{fname}" in {n}'
    return None


def ctor_lines(idl, iface, derived, ctors, used_enums):
    """The class's constructor. Every class is made over a handle the page
    answered, and one whose interface declares a constructor takes the
    standard's arguments as well, as `lib.dom` declares them: the two are
    overloads told apart by the first argument, a string, a number, a
    function, a list or a dictionary's required member being none of them
    a handle. `make<Iface>` below is the construction itself. A derived
    class without a constructor of its own still declares the handle one,
    so a base's construction is not inherited under its name."""
    assign = (lambda x: f"super({x});") if derived else (lambda x: f"this.raw = {x};")
    if not ctors:
        return [f"  constructor(raw: JsHandle) {{ {assign('raw')} }}"]
    if len({id(v.member) for v in ctors}) > 1:
        sys.exit(f"{iface} declares two constructors, which one implementation cannot tell apart")
    arities = sorted(ctors, key=lambda v: len(v.params))
    full = arities[-1]
    params = ctor_params(idl, full)
    sig = signature(idl, full, len(arities[0].params), used_enums)
    names = [p.name for p in params]
    lines = []
    if not params:
        lines.append("  constructor(raw?: JsHandle) {")
        lines.append(f"    if (raw === undefined) {assign(f'make{iface}()')}")
        lines.append(f"    else {assign('raw')}")
        lines.append("  }")
        return lines
    first = params[0]
    # The construction's own arguments, which the implementation signature
    # takes as optional because the handle constructor beside it passes one:
    # a required one is `name!` there, as a program writing these two
    # overloads by hand would.
    make = f"make{iface}({', '.join(n if i == 0 or p.optional or p.variadic else n + '!' for i, (n, p) in enumerate(zip(names, params)))})"
    test = None if first.variadic else ctor_test(idl, first)
    if test is None:
        lines.append(f"  /// `new {iface}({first.name})` cannot be told from the handle constructor by its")
        lines.append("  /// first argument, so the construction is `create`.")
        lines.append(f"  static create({', '.join(sig)}): {iface} {{ return new {iface}({make}); }}")
        lines.append(f"  constructor(raw: JsHandle) {{ {assign('raw')} }}")
        return lines
    optional = first.optional
    lines.append("  constructor(raw: JsHandle);")
    lines.append(f"  constructor({', '.join(sig)});")
    lines = narrowed_lines(ctors) + lines
    impl = []
    for i, (one, p) in enumerate(zip(sig, params)):
        head, _, tail = one.partition(": ")
        if i == 0:
            if "=>" in tail:
                tail = f"({tail})"
            impl.append(f"{first.name}{'?' if optional else ''}: JsHandle | {tail}")
        elif p.variadic:
            impl.append(one)
        else:
            impl.append(f"{p.name}?: {tail}")
    lines.append(f"  constructor({', '.join(impl)}) {{")
    if optional:
        lines.append(f"    if ({first.name} === undefined) {assign(make)}")
        lines.append(f"    else if ({test}) {assign(make)}")
    else:
        lines.append(f"    if ({test}) {assign(make)}")
    lines.append(f"    else {assign(first.name)}")
    lines.append("  }")
    return lines


def make_lines(idl, iface, ctors, used_enums):
    """The construction behind `new Iface(...)`: the staging, then the
    arity the arguments given select."""
    arities = sorted(ctors, key=lambda v: len(v.params))
    full = arities[-1]
    sig = signature(idl, full, len(arities[0].params), used_enums)
    lines = [f"function make{iface}({', '.join(sig)}): JsHandle {{"]
    lines.extend(stage_lines(idl, full, full.staged.name if full.staged else None, "  "))
    for v in arities[:-1]:
        nxt = full.params[len(v.params)].name
        lines.append(f"  if ({nxt} === undefined) return {ts_call(idl, v)};")
    lines.append(f"  return {ts_call(idl, full)};")
    lines.append("}")
    return lines


def iterator_lines(idl, iface, vs):
    """`for (const x of list)` and `[...list]` over an interface the
    standard indexes: `list[i]` has no spelling on a class here, `item(i)`
    is what it reads, and the iterator walks that under `length`."""
    item = next((v for v in vs if v.member.kind == "op" and v.member.name == "item" and len(v.params) == 1), None)
    indexed = next((v for v in vs if v.member.kind == "op" and v.member.indexed), None)
    length = next((v for v in vs if v.member.kind == "attr" and v.member.name == "length"), None)
    v = item or indexed
    if v is None or length is None:
        return []
    elem = v.member.ret
    t = ts_ret(idl, Type(elem.idl, False, elem.args))
    read = f"this.item(i)" if item is not None else ts_call(idl, indexed, ["i"])
    read = ts_wrap(idl, elem, read) if item is None else read
    how = ("`item(i)` under `length`:\n  /// `list[i]` has no spelling on a class here, and `item(i)` is it."
           if item is not None else
           "the standard's own indexed getter under\n  /// `length`, since `list[i]` has no spelling on a class here and this\n  /// interface has no `item(i)` either.")
    return [
        f"  /// `for (const x of list)` and `[...list]`, over {how}",
        f"  *[Symbol.iterator](): IterableIterator<{t}> {{",
        f"    for (let i = 0; i < this.length; i++) yield {read}{'!' if elem.nullable else ''};",
        "  }",
    ]


if __name__ == "__main__":
    main()
