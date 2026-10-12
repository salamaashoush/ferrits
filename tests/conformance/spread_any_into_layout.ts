// A value of no known properties spread into an object whose layout is
// declared: each property the layout names is asked of the value as the
// program runs, and one it has not got stays as it was written.
type Info = { name: string; ci?: boolean; [meta: string]: any };
type Row = [name: string, env?: string, meta?: Record<string, any>];
const rows: Row[] = [["A"], ["B", "B_ENV", { ci: false }], ["C", undefined, { ci: true }], ["D", "x", { name: "renamed" }], ["E", "x", {}]];

function detect(row: Row): Info {
  return { name: row[0].toLowerCase(), ...(row[2] as any) };
}
for (const row of rows) {
  const info = detect(row);
  console.log(info.name, info.ci, info.ci === undefined, "ci" in info);
}

interface Options {
  host: string;
  port?: number;
  secure?: boolean;
}
function options(given: unknown): Options {
  return { host: "localhost", port: 80, ...(given as any) };
}
function insecure(given: unknown): Options {
  return { ...(given as any), secure: false };
}
console.log(JSON.stringify(options({ port: 8080 })), JSON.stringify(options(null)), JSON.stringify(options(undefined)));
console.log(JSON.stringify(options({ host: "example.com", secure: true })), JSON.stringify(options(7)));
console.log(JSON.stringify(insecure({ host: "h" })), JSON.stringify(insecure({ host: "h", port: 1, secure: true })));
