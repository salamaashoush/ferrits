import { Context, Effect, Layer, ManagedRuntime } from "effect";

const events: string[] = [];

class CounterBase extends Context.Service<CounterBase, { readonly id: number }>()("ext/CounterBase") {}
class ServiceA extends Context.Service<ServiceA, { readonly a: number }>()("ext/ServiceA") {}
class ServiceB extends Context.Service<ServiceB, { readonly b: number }>()("ext/ServiceB") {}
class ServiceC extends Context.Service<ServiceC, { readonly total: number }>()("ext/ServiceC") {}

const MultiplierRef = Context.Reference<number>("ext/MultiplierRef", {
  defaultValue: () => 10
});

let baseBuilds = 0;
const BaseLayer = Layer.effect(
  CounterBase,
  Effect.acquireRelease(
    Effect.sync(() => {
      baseBuilds++;
      events.push(`acquire:base:${baseBuilds}`);
      return { id: baseBuilds };
    }),
    (base) => Effect.sync(() => { events.push(`release:base:${base.id}`); })
  )
);

const LayerA = Layer.effect(
  ServiceA,
  Effect.gen(function*() {
    const base = yield* CounterBase;
    events.push(`build:A:${base.id}`);
    return { a: base.id * 3 };
  })
).pipe(Layer.provide(BaseLayer));

const LayerB = Layer.effect(
  ServiceB,
  Effect.gen(function*() {
    const base = yield* CounterBase;
    events.push(`build:B:${base.id}`);
    return { b: base.id * 5 };
  })
).pipe(Layer.provide(BaseLayer));

const LayerC = Layer.effect(
  ServiceC,
  Effect.gen(function*() {
    const a = yield* ServiceA;
    const b = yield* ServiceB;
    return { total: a.a + b.b };
  })
).pipe(Layer.provideMerge(Layer.mergeAll(LayerA, LayerB)));

const program = Effect.gen(function*() {
  const c = yield* ServiceC;
  const a = yield* ServiceA;
  const defMult = yield* MultiplierRef;
  const overMult = yield* MultiplierRef.pipe(Effect.provideService(MultiplierRef, 4));
  return { total: c.total, a: a.a, defMult, overMult, baseBuilds };
});

const rt = ManagedRuntime.make(LayerC);
const out1 = await rt.runPromise(program);
const out2 = await rt.runPromise(program);
await rt.dispose();

console.log(JSON.stringify({ out1, out2, baseBuilds, events }));
