// A package whose types live in a separate `@types/` package, which is how
// most of npm that predates TypeScript is typed.
//
// Two rules make this work and neither is a preference. A specifier this file
// only ever reaches for a *type* is resolved as a declaration and nothing else
// is loaded: `import type { Widget } from "acme-widget"` wants
// `@types/acme-widget` and not the package's JavaScript, and resolving it the
// way a value import is resolved compiled the package instead.
//
// And every import inside a declaration file is one of those, whatever it is
// written as: a `.d.ts` has no runtime, so `import * as core from "..."` in one
// cannot reach a value at run time however much it looks like it can. Reading
// those as value imports is what pulled a package's JavaScript, and its
// dependencies' under it, into a program that asked for one type.
import type { Widget } from "acme-widget";
import { build } from "acme-widget";

const w: Widget = { label: "gauge", width: 3 };
console.log(build(w.label, w.width));
