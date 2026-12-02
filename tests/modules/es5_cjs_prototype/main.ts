import Counter from "./counter.js";
import { scale } from "./utils.cjs";

class TaggedCounter extends Counter {
  tag: string;
  constructor(tag: string, start: number) {
    super(start);
    this.tag = tag;
  }
  bump(key: string): number {
    this.inc(key, Counter.defaultStep);
    return this.getTotal();
  }
}

const c = new Counter(10);
c.add("a", 3).inc("b", 4);
console.log(c.getTotal(), c.hasKey("a"), c.hasKey("c"), c instanceof Counter);

const t = new TaggedCounter("gpu", 100);
console.log(t.tag, t.bump("draw"), t.hasKey("draw"), t instanceof Counter, t instanceof TaggedCounter);
console.log(Counter.defaultStep, scale(21));
