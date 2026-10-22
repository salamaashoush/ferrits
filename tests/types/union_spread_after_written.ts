// A union of layouts spread after properties whose values are settled, which
// is how Hono's cookie helper defaults a path: each member's property wins
// where the member has it, and a member that may lack it keeps the default.
type Options = { path?: string; maxAge?: number } & (
  | { partitioned: true; secure: true }
  | { partitioned?: boolean; secure?: boolean }
);

function show(name: string, o: Options): string {
  return `${name} ${JSON.stringify(o)} ${Object.keys(o).join(",")}`;
}

function cookie(name: string, opt?: Options): string {
  if (opt?.maxAge === 1) return show(name, { path: "/", ...opt, secure: true });
  return show(name, { path: "/", ...opt });
}

console.log(cookie("salama"));
console.log(cookie("ashoush", { maxAge: 1 }));
console.log(cookie("salama", { path: "/x", partitioned: true, secure: true }));
console.log(cookie("ashoush", { secure: false }));
