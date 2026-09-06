interface View { (): number; invoke: (value: number, ...rest: number[]) => number; }
const decorated = Object.assign((): number => 0, {
  invoke: (value: number, extra: number = 10): number => value + extra
});
const view: View = decorated;
console.log(view.invoke(1, 2, 3));
console.log(view.invoke(1));
console.log(view.invoke === decorated.invoke);
const held = view.invoke;
decorated.invoke = (value: number, extra: number = 20): number => value + extra;
console.log(held(1), view.invoke(1), held === view.invoke);
