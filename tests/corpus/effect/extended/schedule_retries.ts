import { Cause, Effect, Exit, Schedule } from "effect";

const program = Effect.gen(function*() {
  // 1. Effect.retry with Schedule.recurs
  let attempts = 0;
  const retried = yield* Effect.suspend(() => {
    attempts++;
    return attempts < 4 ? Effect.fail(`try-${attempts}`) : Effect.succeed(`ok-${attempts}`);
  }).pipe(Effect.retry(Schedule.recurs(5)));

  // 2. Effect.repeat with Schedule.recurs + collect outputs
  let tick = 0;
  const repeatCount = yield* Effect.sync(() => { tick += 2; return tick; }).pipe(
    Effect.repeat(Schedule.recurs(3))
  );

  // 3. Exhausted retry -> Cause inspection
  let badAttempts = 0;
  const failedExit = yield* Effect.suspend(() => {
    badAttempts++;
    return Effect.fail({ _tag: "Transient" as const, n: badAttempts });
  }).pipe(
    Effect.retry(Schedule.recurs(2)),
    Effect.exit
  );
  const failTag = Exit.isFailure(failedExit)
    ? Cause.hasFails(failedExit.cause)
    : false;
  const squashed = Exit.isFailure(failedExit)
    ? (Cause.squash(failedExit.cause) as { _tag: string; n: number })
    : null;

  // 4. Cause.die + catchDefect / sandbox
  const defectExit = yield* Effect.die("fatal-defect").pipe(Effect.exit);
  const hasDie = Exit.isFailure(defectExit) && Cause.hasDies(defectExit.cause);
  const recoveredDefect = yield* Effect.die("boom").pipe(
    Effect.catchDefect((d) => Effect.succeed(`caught:${String(d)}`))
  );

  // 5. Schedule.whileInput conditional retry
  let condAttempts = 0;
  const condExit = yield* Effect.suspend(() => {
    condAttempts++;
    return Effect.fail(condAttempts);
  }).pipe(
    Effect.retry(Schedule.while(Schedule.forever, (meta) => Effect.succeed((meta.input as number) < 3))),
    Effect.exit
  );
  const condSquashed = Exit.isFailure(condExit) ? Cause.squash(condExit.cause) : null;

  return { retried, attempts, tick, repeatCount, badAttempts, failTag, squashed, hasDie, recoveredDefect, condAttempts, condSquashed };
});

console.log(JSON.stringify(await Effect.runPromise(program)));
