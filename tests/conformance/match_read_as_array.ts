const RE = /^(\d+)\.(\d+)\.(\d+)(?:-([\w.]+))?(?:\+([\w.]+))?$/;
function parse(v: string) {
  const m = RE.exec(v.trim());
  if (!m) return undefined;
  const [, major, minor, patch, pre, build] = m as unknown as (string | undefined)[];
  return { major: Number(major), minor: Number(minor), patch: Number(patch), pre, build };
}
console.log(parse("1.2.3"), parse("4.5.6-beta.1+x"), parse("nope"));
const loose: unknown = RE.exec("7.8.9");
console.log(Array.isArray(loose), (loose as (string | undefined)[]).length);
export {};
