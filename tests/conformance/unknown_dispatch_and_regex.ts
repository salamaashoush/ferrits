// Conformance coverage for general AOT dispatch, array identity through
// `unknown`, interface-to-union narrowing, class getters in structural views,
// uninitialized `any` locals, and regex capture-group backtracking.

// 1. Array<Class> identity & subclass writes through `unknown`
class BaseSource {
  id: number;
  constructor(id: number) {
    this.id = id;
  }
  tag(): string {
    return `base:${this.id}`;
  }
}

class ImageSource extends BaseSource {
  w: number;
  constructor(id: number, w: number) {
    super(id);
    this.w = w;
  }
  override tag(): string {
    return `img:${this.id}:${this.w}`;
  }
}

class Holder {
  items: BaseSource[] = [];
  count = 0;
}

const holder = new Holder();
const holderAny: any = holder;
const s0: any = new BaseSource(1);
const s1: any = new ImageSource(2, 64);
holderAny.items[holderAny.count++] = s0;
holderAny.items[holderAny.count++] = s1;
console.log("arr_len", holder.items.length, holder.count);
console.log("arr_tags", holder.items[0]!.tag(), holder.items[1]!.tag());

// 2. Interface -> union narrowing (`ShapePrimitive` -> `Circle | Ellipse | RoundedRect`)
//    Must test every member of the union, not just the first!
interface ShapePrim {
  readonly kind: string;
  area(): number;
}
class CircleShape implements ShapePrim {
  readonly kind = "circle";
  r: number;
  constructor(r: number) {
    this.r = r;
  }
  area(): number {
    return Math.round(Math.PI * this.r * this.r);
  }
}
class EllipseShape implements ShapePrim {
  readonly kind = "ellipse";
  rx: number;
  ry: number;
  constructor(rx: number, ry: number) {
    this.rx = rx;
    this.ry = ry;
  }
  area(): number {
    return Math.round(Math.PI * this.rx * this.ry);
  }
}
class RoundedRectShape implements ShapePrim {
  readonly kind = "roundRect";
  w: number;
  h: number;
  r: number;
  constructor(w: number, h: number, r: number) {
    this.w = w;
    this.h = h;
    this.r = r;
  }
  area(): number {
    return this.w * this.h;
  }
}
type RoundedUnion = CircleShape | EllipseShape | RoundedRectShape;

function describeShape(s: ShapePrim): string {
  const narrowed = (s as unknown) as RoundedUnion;
  if (narrowed.kind === "circle") return `c:${narrowed.r}`;
  if (narrowed.kind === "ellipse") return `e:${narrowed.rx}x${narrowed.ry}`;
  return `rr:${narrowed.w}x${narrowed.h}:${narrowed.r}`;
}

const shapes: ShapePrim[] = [
  new CircleShape(5),
  new EllipseShape(4, 3),
  new RoundedRectShape(10, 20, 4),
];
console.log("iface_sum", shapes.map(describeShape).join(","));

// 3. `unknown` -> `ArrayBuffer | ArrayBufferView` (TypedArray matching Iface in Sum)
function byteLenOf(src: ArrayBuffer | ArrayBufferView): number {
  return src.byteLength;
}
const u8Unknown: unknown = new Uint8Array([1, 2, 3, 4, 5]);
const abUnknown: unknown = new ArrayBuffer(12);
console.log(
  "buf_view",
  byteLenOf(u8Unknown as ArrayBuffer | ArrayBufferView),
  byteLenOf(abUnknown as ArrayBuffer | ArrayBufferView),
);

// 4. Class subclass matching base class in `unknown` -> `Iface` view (`DescAsk::Class`)
interface TaggedView {
  id: number;
  tag(): string;
}
class OtherTagged implements TaggedView {
  id: number;
  constructor(id: number) {
    this.id = id;
  }
  tag(): string {
    return `other:${this.id}`;
  }
}
function readTagged(v: TaggedView): string {
  return `${v.id}/${v.tag()}`;
}
const baseBoxed: unknown = new BaseSource(10);
const subBoxed: unknown = new ImageSource(11, 128);
console.log(
  "desc_class_view",
  readTagged(new OtherTagged(9)),
  readTagged(baseBoxed as TaggedView),
  readTagged(subBoxed as TaggedView),
);

// 5. Class getters projected into structural layouts through a view
interface HasMetric {
  get metric(): number;
}
interface MetricLayout {
  metric: number;
  label: string;
}
class Gauge implements HasMetric {
  label: string;
  private raw: number;
  constructor(label: string, raw: number) {
    this.label = label;
    this.raw = raw;
  }
  get metric(): number {
    return this.raw * 2;
  }
}
function copyMetric(m: MetricLayout): string {
  return `${m.label}=${m.metric}`;
}
const g = new Gauge("fps", 72);
console.log("getter_layout", copyMetric(g));

// 6. Uninitialized `let x: any;` initializes to `undefined`
function uninitAny(flag: boolean): string {
  let slot: any;
  const before = typeof slot;
  if (flag) {
    slot = { k: 9 };
  }
  return `${before}:${slot ? slot.k : "none"}`;
}
console.log("uninit", uninitAny(false), uninitAny(true));

// 7. Regex capture-group backtracking (non-greedy & greedy)
const tpl = "a={{one}}, b={{two}}, c={{three}}";
const parts: string[] = [];
const re = /\{\{(.*?)\}\}/g;
let m: RegExpExecArray | null;
while ((m = re.exec(tpl)) !== null) {
  parts.push(m[1]!);
}
const greedy = "xxabca".match(/(.*)a/);
const split = "aaaa".match(/(a+)(a+)/);
console.log(
  "regex",
  parts.join("|"),
  greedy ? greedy[1]! : "no",
  split ? `${split[1]!}+${split[2]!}` : "no",
);

// 8. Function `.call` / `.apply` `this` forwarding
class Counter {
  total = 0;
  add(n: number): number {
    this.total += n;
    return this.total;
  }
}
function addTo(this: Counter, n: number): number {
  return this.add(n);
}
const fc = new Counter();
console.log("call_this", addTo.call(fc, 4), addTo.apply(fc, [3]), fc.total);

export {};
