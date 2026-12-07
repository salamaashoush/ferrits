// Wave C: `node:util` complete parity conformance test.
import * as util from "node:util";

// 1. MIMEType & MIMEParams
const m = new util.MIMEType('Text/HTML; Charset="utf-8"; foo=bar');
console.log("mime:", m.type, m.subtype, m.essence, m.toString(), JSON.stringify(m));
console.log("params:", m.params.get("charset"), m.params.has("foo"), m.params.has("nope"), m.params.toString());
m.params.set("a", "b c");
m.params.delete("foo");
console.log("params after:", m.toString(), [...m.params.keys()].join(","), [...m.params.values()].join(","));
const parsed = util.MIMEType.parse("application/json; charset=utf-8");
console.log("parse:", parsed ? parsed.essence : "null", util.MIMEType.parse("not-valid"));

// 2. util.diff
console.log("diff arr:", JSON.stringify(util.diff(["a", "b", "c"], ["a", "x", "c"])));
console.log("diff str:", JSON.stringify(util.diff("a\nb\nc", "a\nx\nc")));

// 3. util.convertProcessSignalToExitCode
console.log("sig:",
  util.convertProcessSignalToExitCode("SIGINT"),
  util.convertProcessSignalToExitCode("SIGTERM"),
  util.convertProcessSignalToExitCode("SIGKILL"),
);

// 4. util.formatWithOptions, util.isArray, util.debug
console.log("fmt:", util.formatWithOptions({ colors: false }, "%s %d", "hi", 42));
console.log("isArray:", util.isArray([1, 2]), util.isArray("no"));
console.log("debug===debuglog:", util.debug === util.debuglog);

// 5. util.debounce & util.throttle
let debCount = 0;
const deb = util.debounce(() => { debCount++; }, 10);
deb();
deb();
deb();

let thrCount = 0;
const thr = util.throttle(() => { thrCount++; }, 1, 50);
thr();
thr();

await new Promise<void>((r) => setTimeout(r, 30));
console.log("debounce/throttle:", debCount, thrCount);
