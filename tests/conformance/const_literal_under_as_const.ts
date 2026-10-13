// A `const` read under `as const` keeps the literal types its initialiser
// has, so a literal built from it fits a member declared as those literals.
// The function it is handed to is compiled for that literal's own layout, and
// its `= {}` default is still checked against what the parameter declares.
const GROUPS = ["dependencies", "devDependencies", "optionalDependencies"] as const;
type Group = (typeof GROUPS)[number];
interface ProjectOptions { dir?: string; log?: (message: string, level: "info" | "warn") => void }
interface Experimental { resolvePool?: number; linkPool?: Partial<{ size: number; packages: number }> }
interface DedupeOptions extends ProjectOptions { production?: boolean; verify?: boolean; experimental?: Experimental }
interface WorkspaceOptions { workspaces?: "all" | string[] }
interface AddOptions extends DedupeOptions, WorkspaceOptions { group?: Group; exact?: boolean }
interface Cli { dir?: string; production?: boolean; verify?: boolean; resolvePool?: number; linkPool?: Partial<{ size: number; packages: number }>; workspaces?: boolean; workspace?: string[]; dev?: boolean; optional?: boolean; exact?: boolean }
function add(specs: string[], options: AddOptions = {}): string {
  return [specs.join("+"), options.dir ?? "-", options.group ?? "dependencies", String(options.exact), JSON.stringify(options.workspaces ?? null), String(options.experimental?.resolvePool)].join(" ");
}
function dedupe(options: DedupeOptions = {}): string {
  return [options.dir ?? "-", String(options.production)].join(" ");
}
const note = (message: string, level: "info" | "warn"): void => { console.log(level, message); };
function dispatch(cli: Cli): string[] {
  const base = { dir: cli.dir, log: note };
  const installs = { ...base, production: cli.production, verify: cli.verify, experimental: { resolvePool: cli.resolvePool, linkPool: cli.linkPool } };
  const workspaces = cli.workspaces ? ("all" as const) : cli.workspace;
  const group = cli.dev ? "devDependencies" : cli.optional ? "optionalDependencies" : undefined;
  const options = { ...installs, workspaces, group, exact: cli.exact } as const;
  return [dedupe(installs), add(["a", "b"], options)];
}
console.log(dispatch({ dir: "/x", dev: true, exact: true, workspaces: true }));
console.log(dispatch({ optional: true, workspace: ["w"], resolvePool: 2 }));
console.log(dispatch({}));

const mode = Math.random() < 2 ? "fast" : "slow";
const level = mode === "fast" ? 3 : undefined;
const picked = { mode, level, on: true } as const;
function run(options: { mode: "fast" | "slow"; level?: 1 | 2 | 3; on: boolean }): string {
  return `${options.mode} ${options.level ?? 0} ${options.on}`;
}
console.log(run(picked), run({ mode, on: false }));
