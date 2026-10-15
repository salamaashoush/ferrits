// An array literal holding a boolean beside an `unknown`: its elements are
// `unknown`s, each kept as itself, never read into the first one's type.
interface Platform { os: string; cpu: string; libc?: string }
interface Inputs { production: boolean; store: string; hosts: unknown; platform: unknown }
// The host is a parameter rather than `process.platform`, which a WebAssembly
// build answers as `wasi` where node answers `linux`.
const host: string = "linux";
function current(): Platform { return { os: host, cpu: "x64", libc: host === "linux" ? "glibc" : undefined }; }
function settingsIn(registry: string, scopes: Record<string, string>): Inputs {
  return { production: false, store: "/s", hosts: [registry, scopes], platform: current() };
}
function settingsOf(inputs: Inputs): string {
  const { production, store, hosts, platform } = inputs;
  return JSON.stringify([production, store, true, hosts, platform]);
}
console.log(settingsOf(settingsIn("https://r", {})));
const u: unknown = current();
console.log(JSON.stringify(u), JSON.stringify([u]), JSON.stringify({ u }));
export {};
