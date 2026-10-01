// An intersection of interfaces written as a member of another interface,
// read before their `extends` clauses were merged in: the join holds what
// each inherits as well as what each declares.

interface P { dir?: string; log?: (m: string, l: string) => void }
interface R { registry?: string }
interface D extends P, R { verify?: boolean }
interface I extends D { production?: boolean }
interface A extends I { exact?: boolean }
interface Run extends P { workspaces?: boolean | string[] }
interface Context { options: I & A & Run; dedupe: boolean }
function context(options: Context["options"], dedupe = false): Context {
  const log = options.log ?? (() => {});
  log("hi", "warn");
  return { options, dedupe };
}
const c = context({ dir: "/x", production: true, workspaces: ["a"] });
console.log(c.options.dir, c.options.production, c.options.workspaces, c.dedupe);
