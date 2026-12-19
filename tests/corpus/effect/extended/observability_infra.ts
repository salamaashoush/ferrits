import { Cache, Config, ConfigProvider, Duration, Effect, Logger, LogLevel, Metric, Pool, References, Tracer } from "effect";

const program = Effect.gen(function*() {
  // 1. Cache hit / miss / invalidate
  let lookups = 0;
  const cache = yield* Cache.make({
    capacity: 16,
    timeToLive: Duration.minutes(1),
    lookup: (key: string) => Effect.sync(() => { lookups++; return `${key}:${lookups}`; })
  });
  const c1 = yield* Cache.get(cache, "a");
  const c2 = yield* Cache.get(cache, "a");
  const c3 = yield* Cache.get(cache, "b");
  yield* Cache.invalidate(cache, "a");
  const c4 = yield* Cache.get(cache, "a");

  // 2. Pool acquire / reuse / release
  let poolCreated = 0;
  const poolEvents: string[] = [];
  const poolResult = yield* Effect.scoped(Effect.gen(function*() {
    const pool = yield* Pool.make({
      acquire: Effect.acquireRelease(
        Effect.sync(() => { poolCreated++; poolEvents.push(`acq:${poolCreated}`); return poolCreated; }),
        (id) => Effect.sync(() => { poolEvents.push(`rel:${id}`); })
      ),
      size: 2
    });
    const r1 = yield* Pool.use(pool, (id) => Effect.succeed(id * 10));
    const r2 = yield* Pool.use(pool, (id) => Effect.succeed(id * 10));
    return [r1, r2];
  }));

  // 3. Metrics (counter + gauge)
  const reqCounter = Metric.counter("ext_requests_total");
  const tempGauge = Metric.gauge("ext_temp_c");
  yield* Metric.update(reqCounter, 3);
  yield* Metric.update(reqCounter, 2);
  yield* Metric.update(tempGauge, 42);
  const counterVal = yield* Metric.value(reqCounter);
  const gaugeVal = yield* Metric.value(tempGauge);

  // 4. Config + ConfigProvider.fromUnknown
  const AppConfig = Config.all({
    host: Config.String("host"),
    port: Config.Int("port"),
    debug: Config.Boolean("debug")
  });
  const provider = ConfigProvider.fromUnknown({ host: "localhost", port: "8080", debug: "true" });
  const cfg = yield* AppConfig.pipe(
    Effect.provide(ConfigProvider.layer(provider))
  );

  // 5. Custom Logger + LogLevel + Tracer span
  const logs: string[] = [];
  const customLogger = Logger.make(({ logLevel, message }) => {
    logs.push(`${logLevel}:${String(message)}`);
  });
  const spanNames: string[] = [];
  const customTracer = Tracer.make({
    span(options) {
      spanNames.push(options.name);
      return Tracer.nativeTracer.span(options);
    }
  });
  yield* Effect.gen(function*() {
    yield* Effect.logInfo("hello-info");
    yield* Effect.logDebug("hidden-debug");
    yield* Effect.logWarning("hello-warn");
  }).pipe(
    Effect.withSpan("ext-work-span"),
    Effect.provideService(References.MinimumLogLevel, "Info"),
    Effect.provide(Logger.layer([customLogger])),
    Effect.provideService(Tracer.Tracer, customTracer)
  );

  return {
    cache: { c1, c2, c3, c4, lookups },
    pool: { poolResult, poolCreated, poolEvents },
    metrics: { counter: counterVal.count, gauge: gaugeVal.value },
    cfg,
    logs,
    spanNames,
    logOrder: LogLevel.isGreaterThan("Error", "Info")
  };
});

console.log(JSON.stringify(await Effect.runPromise(program)));
