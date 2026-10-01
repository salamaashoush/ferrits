// Patterns the emitted matcher cannot match, which libregexp matches instead:
// a count over a group, lookahead and lookbehind, a backreference, the `u` and
// `v` flags, and a pattern built at run time with any of them. An optional
// group reaches a replacement function as `undefined`.

const NAME_RE = /^(?:@([^/]+)\/)?([^/]+)$/;
console.log(NAME_RE.exec("@scope/pkg"), NAME_RE.exec("plain"));
const SEGMENT = /^(?!\.{1,2}$)[\w.@+~-]+$/;
console.log(SEGMENT.test(".."), SEGMENT.test("a.b"), SEGMENT.test("."));
const ENV_EXPR = /(?<!\\)(\\*)\$\{([^${}?]+)(\?)?\}/g;
console.log("a ${HOME} b \\${X} ${Y?}".replace(ENV_EXPR, (_m, esc, name, opt) => `[${esc}|${name}|${opt}]`));
console.log(/^(["']).*\1$/.test("'abc'"), /^(["']).*\1$/.test("'abc\""));
console.log("a_b_c".replace(/(?!^)_/g, "-"), "_a_b".replace(/(?!^)_/g, "-"));
console.log(/["%$`!\p{Cc}]/u.test("x\u0007"), /["%$`!\p{Cc}]/u.test("plain"));
const m = /^[=v\s]*0*(\d+)\.0*(\d+)\.0*(\d+)(?:-?([\da-z-]+(?:\.[\da-z-]+)*))?(?:\+.*)?$/i.exec("v1.02.3-beta.1+build");
console.log(m);
console.log("héllo wörld".match(/(?<=l)(o)/g), /(?<w>w)ö(?<r>r)/.exec("héllo wörld")?.groups);
const dyn = new RegExp(`^(?:${["a*", "b?c"].join("|")})$`);
console.log(dyn.test("aaa"), dyn.test("bc"), dyn.test("x"));
const VERSION_RE = new RegExp(String.raw`^(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-((?:0|[1-9]\d*|\d*[a-zA-Z-][\da-zA-Z-]*)(?:\.(?:0|[1-9]\d*|\d*[a-zA-Z-][\da-zA-Z-]*))*))?$`);
console.log(VERSION_RE.exec("1.20-rc.1"), VERSION_RE.flags, /a/u.unicode, /a/v.unicodeSets, /a/v.flags);

console.log("ab12cd".replace(/(?<letter>[a-z])(?=\d)/g, "<$<letter>>"), "aaa".split(/(?:a){1}/));
console.log([..."x1y22z333".matchAll(/([a-z])(\d+)/g)].map((m) => `${m[1]}=${m[2]}@${m.index}`));
const re = new RegExp("(\\w)\\1", "g");
console.log("aabbcd".match(re), re.lastIndex, re.test("xx"), re.lastIndex);
console.log("😀a😀".replace(/(?<=😀)a/u, "b"), /^.$/u.test("😀"), /^.$/.test("😀"));
const wide = new RegExp("^.$");
console.log(wide.test("😀"), wide.test("é"), "a😀b".replace(/😀/g, "_"), /^[^a]{2}$/.test("😀"));
console.log("x$1y".replace(/(\$)(\d)/, "[$`|$'|$&|$2$1]"), "k=v".replace(/(?<k>\w)=(?<v>\w)/, "$<v>=$<k>$<none>"));
