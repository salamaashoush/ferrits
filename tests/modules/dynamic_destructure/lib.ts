export async function findRoot(cwd: string, proofs = true): Promise<{ dir: string; proofs: boolean }> {
  return { dir: cwd + "/root", proofs };
}
export function metadataDir(store: string): string { return store + "/meta"; }
export const VERSION = 3;
