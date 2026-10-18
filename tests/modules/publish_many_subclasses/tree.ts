export abstract class Node { kids: Node[] = []; depth: number; constructor(depth: number) { this.depth = depth; } abstract describe(): string;
  count(): number { let n = 1; for (const k of this.kids) n += k.count(); return n; } }
export class A extends Node { a = "a"; describe(): string { return this.a + this.depth; } }
export class B extends Node { b = [1]; describe(): string { return "b" + this.b.length; } }
export class C extends Node { c = { x: 1 }; describe(): string { return "c" + this.c.x; } }
export class D extends Node { d = 4; describe(): string { return "d" + this.d; } }
export class E extends A { e = "e"; describe(): string { return this.a + this.e; } }
