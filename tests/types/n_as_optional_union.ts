// An assertion from a union of two interfaces that may also be undefined,
// which is how an overloaded constructor's implementation reads its
// options: the tag says which layout is in there, as it does without the
// undefined.
interface Frame { x?: number; name?: string; }
interface Planes { format: string; width: number; name?: string; }

class Source {
  readonly kind: string;
  constructor(from: Source | null, init?: Frame);
  constructor(from: null, init: Planes);
  constructor(from: Source | null, init?: Frame | Planes) {
    if (from === null) {
      const b = init as Planes;
      this.kind = `buffer ${b.format} ${b.width} ${b.name ?? "-"}`;
    } else {
      const f = (init ?? {}) as Frame;
      this.kind = `frame ${f.x ?? 0} over ${from.kind}`;
    }
  }
}

const a = new Source(null, { format: "I420", width: 4, name: "a" });
const b = new Source(a, { x: 5 });
const c = new Source(b);
console.log(a.kind);
console.log(b.kind);
console.log(c.kind);

const maybe: Frame | Planes | undefined = { format: "NV12", width: 2 };
console.log((maybe as Planes).format);
