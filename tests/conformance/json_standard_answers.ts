const m = new Map<string, number>([["a", 1]]);
const s = new Set<number>([1, 2]);
console.log(JSON.stringify(m), JSON.stringify(s), JSON.stringify({ m, s }), JSON.stringify([m]));
console.log(JSON.stringify(new Uint8Array([1, 2, 3])), JSON.stringify(new Float64Array([0.5])));
const f = (): number => 1;
const sym = Symbol("x");
console.log(JSON.stringify({ f, n: 1 }), JSON.stringify([f, f]), JSON.stringify({ sym, n: 2 }), JSON.stringify([sym]), JSON.stringify({ re: /x/g, p: Promise.resolve(1) }));
try { JSON.stringify({ big: 10n }); } catch (e) { console.log(e instanceof TypeError, (e as Error).message); }
try { JSON.stringify([1n]); } catch (e) { console.log((e as Error).message); }
console.log(JSON.stringify({ ok: true }));
