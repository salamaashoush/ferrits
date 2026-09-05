type Handler = { on?: (n: number) => number };
const h: Handler = { on: (n) => n * 2 };
const none: Handler = {};
console.log(h.on?.(4) ?? -1, none.on?.(4) ?? -1);
