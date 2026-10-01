// An assignment is worth what it stored, and `??=` may store a value that
// is itself absent, leaving the target possibly absent rather than refused.

const normalized = new Map<string, string>();
function norm(target: string): string {
  let clean = normalized.get(target);
  if (clean === undefined) normalized.set(target, (clean = target.toLowerCase()));
  return clean;
}
async function read(ok: boolean): Promise<string | undefined> { return ok ? "text" : undefined; }
async function lock(text?: string): Promise<string> {
  text ??= await read(false);
  if (text !== undefined) return text;
  text ??= await read(true);
  return text ?? "none";
}
console.log(norm("ABC"), norm("ABC"), normalized.size);
lock().then(console.log);
lock("given").then(console.log);
