interface Stats { entries: number; reused: number }
interface InstallResult {
  packages: number;
  upToDate: boolean;
  missingOptional: string[];
  stats: Stats;
}
interface Ctx { replaced?: { dir: string }; closed: number }
async function installed(ctx: Ctx, fail: boolean): Promise<InstallResult> {
  await null;
  if (fail) throw new Error("boom");
  const missing: string[] = [];
  return { packages: 2, upToDate: false, missingOptional: missing, stats: { entries: 2, reused: 0 } };
}
function closeEarly(ctx: Ctx): void {
  ctx.closed++;
}
async function installTree(ctx: Ctx, fail: boolean): Promise<InstallResult> {
  return await installed(ctx, fail)
    .catch(async (error: unknown) => {
      const { replaced } = ctx;
      if (replaced && (await Promise.resolve(replaced.dir)) === "x") ctx.closed += 10;
      throw error;
    })
    .finally(() => closeEarly(ctx));
}
const ctx: Ctx = { closed: 0 };
const r = await installTree(ctx, false);
console.log(r.packages, r.missingOptional, r.stats, ctx.closed);
try {
  await installTree(ctx, true);
} catch (e) {
  console.log((e as Error).message, ctx.closed);
}
export {};
