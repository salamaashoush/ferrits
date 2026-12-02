// Conformance test for Batch 5.3+5.4:
// - Rollup/esbuild class expression alias (`const _C = class _C {}; let C = _C;`)
// - Static prototype mixins (`Object.assign(C.prototype, m)` and `Object.defineProperties` helper)
// - Subclass inheritance of mixed-in methods, getters, setters, and field defaults

const _Base = class _Base {
  value: number;
  constructor(v: number) {
    this.value = v;
  }
  baseVal(): number {
    return this.value;
  }
};
(_Base as any).kind = "base-alias";
const Base = _Base;

class Derived extends Base {
  extra: number;
  constructor(v: number, extra: number) {
    super(v);
    this.extra = extra;
  }
}

const d = new Derived(10, 5);
console.log("alias:", d.baseVal(), d.extra, d instanceof Base, d instanceof Derived);

// Mixin helper using Object.defineProperties(Target.prototype, Object.getOwnPropertyDescriptors(src))
function applyMixins(Target: any, ...sources: any[]): void {
  for (const source of sources) {
    Object.defineProperties(Target.prototype, Object.getOwnPropertyDescriptors(source));
  }
}

interface Widget {
  scale: number;
  double(): number;
  get label(): string;
  set label(v: string);
  tag: string;
}

class Widget {
  x: number;
  _label: string;
  constructor(x: number) {
    this.x = x;
    this._label = "w";
  }
}

const mathMixin = {
  scale: 3,
  double(this: Widget): number {
    return this.x * this.scale;
  },
};

const labelMixin = {
  tag: "mixed",
  get label(this: Widget): string {
    return `${this.tag}:${this._label}`;
  },
  set label(this: Widget, v: string) {
    this._label = v;
  },
};

applyMixins(Widget, mathMixin, labelMixin);

class SubWidget extends Widget {
  constructor(x: number) {
    super(x);
  }
}

const w = new Widget(7);
const sw = new SubWidget(9);
sw.label = "sub";
console.log("widget:", w.scale, w.double(), w.label, w.tag);
console.log("subwidget:", sw.scale, sw.double(), sw.label, sw.tag);
