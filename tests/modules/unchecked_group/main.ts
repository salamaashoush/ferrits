// A group the check stage types as a `string` is one where it is used as a
// `string`, and is tested for what it is where it is tested: `m[2] ? a : b`
// still sees a group that did not take part.
function parts(label: string): string {
  const m = label.match(/^:([^{}]+)(?:\{(.+)\})?$/);
  if (!m) return "none";
  const name: string = m[1];
  return m[2] ? `${name}~${m[2]}` : name;
}
console.log(parts(":id"), parts(":id{[0-9]+}"), parts("x"));
