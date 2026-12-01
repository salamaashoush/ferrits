// `node:dns/promises` overlay: shapes CAA records dynamically so only the
// record's actual tag property is present, matching Node.

import * as binding from "tsllvm:internal/dns/promises";

export * from "tsllvm:internal/dns/promises";

export async function resolveCaa(hostname: string): Promise<Record<string, string | number>[]> {
  const raw = await binding._resolveCaa(hostname);
  const out: Record<string, string | number>[] = [];
  for (let i = 0; i < raw.length; i++) {
    const r = raw[i]!;
    const rec: Record<string, string | number> = { critical: r.critical, type: "CAA" };
    rec[r.tag] = r.value;
    out.push(rec);
  }
  return out;
}
