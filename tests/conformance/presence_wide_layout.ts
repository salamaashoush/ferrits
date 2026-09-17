// A layout with more than thirty-two properties, some of which may be left
// out. Which were written is a bit a property, in as many words as the layout
// needs: past the first word a layout used to record nothing at all, so every
// optional property counted as there for `Object.keys`, `in`, a spread and
// a rest. Each of those is asked here of properties in all three words, and of
// an object read out of JSON, where the bits are the document's to set.
//
// Keys are compared sorted where a property is written after the object is
// made: a layout enumerates in its declared order, which contract.md names.

interface Wide { f0?: number; f1?: number; f2?: number; f3?: number; f4?: number; f5?: number; f6?: number; f7?: number; f8?: number; f9?: number; f10?: number; f11?: number; f12?: number; f13?: number; f14?: number; f15?: number; f16?: number; f17?: number; f18?: number; f19?: number; f20?: number; f21?: number; f22?: number; f23?: number; f24?: number; f25?: number; f26?: number; f27?: number; f28?: number; f29?: number; f30?: number; f31?: number; f32?: number; f33?: number; f34?: number; f35?: number; f36?: number; f37?: number; f38?: number; f39?: number; f40?: number; f41?: number; f42?: number; f43?: number; f44?: number; f45?: number; f46?: number; f47?: number; f48?: number; f49?: number; f50?: number; f51?: number; f52?: number; f53?: number; f54?: number; f55?: number; f56?: number; f57?: number; f58?: number; f59?: number; f60?: number; f61?: number; f62?: number; f63?: number; f64?: number; f65?: number; f66?: number; f67?: number; f68?: number; f69?: number; tail: number; }
const w: Wide = { f1: 1, f33: 33, f39: 39, f64: 64, f69: 69, tail: 7 };
console.log(Object.keys(w), JSON.stringify(w), "f34" in w, "f33" in w, "f65" in w, "f64" in w, Object.entries(w).length);
const key: string = Math.random() < 2 ? "f69" : "f0";
console.log(key in w, "f68" in w, Object.hasOwn(w, key), Object.hasOwn(w, "f2"));
const back = JSON.parse('{"f0":0,"f35":35,"f38":38,"f66":66,"tail":8}') as Wide;
console.log(Object.keys(back), JSON.stringify(back), back.f35, back.f36, "f36" in back, "f66" in back);
w.f36 = 36;
w.f67 = 67;
delete w.f1;
delete w.f64;
console.log(Object.keys(w).sort().join(","), Object.entries(w).map(([k, v]) => k + "=" + v).sort().join(","), Object.values(w).length);
const copy = { ...w, f2: 2, f68: 68 };
console.log(Object.keys(copy).sort().join(","), Object.entries(copy).map(([k, v]) => k + "=" + v).sort().join(","));
const { f33, f69, ...others } = copy;
console.log(f33, f69, Object.keys(others).sort().join(","), Object.values(others).length);
function make(n: number): Wide {
  return n > 0 ? { f40: n, tail: 1 } : { f3: n, f45: n, tail: 2 };
}
console.log(Object.keys(make(1)), Object.keys(make(0)), structuredClone(make(0)));
const merged = Object.assign({}, make(1), { f50: 5 });
console.log(Object.keys(merged).sort().join(","));
const dynamic = JSON.parse(JSON.stringify(w)) as Wide;
console.log(Object.keys(dynamic).length, dynamic.f67, dynamic.f1, Object.keys(dynamic).sort().join(",") === Object.keys(w).sort().join(","));
