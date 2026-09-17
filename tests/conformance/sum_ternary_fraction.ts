type R = { ok: true; value: number } | { ok: false; error: string };
function viaLocal(s: string): R {
  const n = Number(s);
  const good = { ok: true as const, value: n };
  const bad = { ok: false as const, error: "bad" };
  return Number.isNaN(n) ? bad : good;
}
const v = viaLocal("2.5");
console.log(v.ok ? v.value : v.error);
const list: R[] = [{ ok: true, value: 1.25 }, { ok: false, error: "e" }];
for (const item of list) console.log(item.ok ? item.value * 2 : item.error);
const maker = (x: number): R => (x > 0 ? { ok: true, value: x / 4 } : { ok: false, error: "neg" });
console.log(JSON.stringify([maker(1), maker(-1)]));
type R2 = { ok: true; value: number } | { ok: false; error: string };
function parseTernary(s: string): R2 {
  const n = Number(s);
  return Number.isNaN(n) ? { ok: false, error: "bad" } : { ok: true, value: n };
}
const viaTernary = parseTernary("3.5");
console.log(viaTernary.ok ? viaTernary.value : viaTernary.error);
