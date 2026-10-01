// An element read by an index written down is narrowed by a test the way a
// property is: `m[3] ? ids(m[3]) : []`.

function ids(s: string): string[] { return s.split("."); }
function parse(v: string) {
  const m = /^(\d+)\.(\d+)(?:-(.+))?$/.exec(v);
  if (!m) return undefined;
  return { major: Number(m[1]), pre: m[3] ? ids(m[3]) : [] };
}
const xs: (string | undefined)[] = ["x", undefined];
if (xs[0]) console.log(xs[0].toUpperCase());
xs[0] = undefined;
console.log(parse("1.2-rc.1"), parse("3.4"), xs[0]);
