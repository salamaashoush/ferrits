// A test on an optional method proves the call it guards, as it proves a
// field holding a function: `view.tag ? view.tag(name) : ...` needs no `?.()`.
interface View {
  tags(): Record<string, string>;
  tag?(name: string): string | undefined;
  versions?(): readonly string[] | undefined;
}
function make(full: boolean): View {
  const tags = { latest: "1.0.0", next: "2.0.0-rc" } as Record<string, string>;
  return full
    ? { tags: () => tags, tag: (n: string) => tags[n], versions: () => ["1.0.0"] }
    : { tags: () => tags };
}
for (const full of [true, false]) {
  const view = make(full);
  const tagged = (name: string) => (view.tag ? view.tag(name) : view.tags()[name]);
  console.log(full, tagged("latest"), tagged("next"));
}
function direct(v: View): string | undefined {
  if (v.tag) return v.tag("latest");
  return undefined;
}
function early(v: View): number {
  if (!v.versions) return -1;
  return v.versions()?.length ?? 0;
}
function typed(v: View): string {
  return typeof v.tag === "function" ? (v.tag("next") ?? "?") : "none";
}
console.log(direct(make(false)), direct(make(true)), early(make(false)), early(make(true)));
console.log(typed(make(true)), typed(make(false)), make(false).versions?.());
