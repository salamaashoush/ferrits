import { BigDecimal, Chunk, Data, Duration, Equal, Exit, Hash, HashMap, HashSet, Match, Option, Redacted, Result } from "effect";

// 1. Option & Result
const opt = Option.some(21).pipe(Option.map((n) => n * 2), Option.filter((n) => n > 40));
const optNone = Option.fromNullishOr<number | null>(null).pipe(Option.getOrElse(() => -1));
const resOk = Result.succeed(10).pipe(Result.flatMap((n) => Result.succeed(n + 5)));
const resErr = Result.fail("bad").pipe(Result.mapError((s) => s.toUpperCase()), Result.flip);
const exitOk = Exit.succeed(7);

// 2. Chunk
const chunk = Chunk.fromIterable([1, 2, 3, 4, 5, 6]).pipe(
  Chunk.map((n) => n * 2),
  Chunk.filter((n) => n >= 6),
  Chunk.append(100)
);

// 3. Data.TaggedClass + Equal + Hash + HashMap + HashSet
class Point extends Data.TaggedClass("Point")<{ readonly x: number; readonly y: number }> {}
const p1 = new Point({ x: 3, y: 4 });
const p2 = new Point({ x: 3, y: 4 });
const p3 = new Point({ x: 5, y: 6 });
const eqSame = Equal.equals(p1, p2);
const eqDiff = Equal.equals(p1, p3);
const hashSame = Hash.hash(p1) === Hash.hash(p2);

const hmap = HashMap.empty<Point, string>().pipe(
  HashMap.set(p1, "origin-ish"),
  HashMap.set(p3, "far")
);
const hmapLookup = HashMap.get(hmap, p2).pipe(Option.getOrElse(() => "missing"));
const hset = HashSet.empty<Point>().pipe(HashSet.add(p1), HashSet.add(p2), HashSet.add(p3));

// 4. BigDecimal + Redacted + Duration
const bdSum = BigDecimal.sum(
  BigDecimal.fromStringUnsafe("12.34"),
  BigDecimal.fromStringUnsafe("0.66")
);
const secret = Redacted.make("top-secret-token");
const secretStr = String(secret);
const secretVal = Redacted.value(secret);
const durMs = Duration.toMillis(Duration.sum(Duration.seconds(2), Duration.millis(250)));

// 5. Match pattern matching
type Shape =
  | { readonly _tag: "Circle"; readonly r: number }
  | { readonly _tag: "Rect"; readonly w: number; readonly h: number };
const area = Match.type<Shape>().pipe(
  Match.tag("Circle", ({ r }) => r * r * 3),
  Match.tag("Rect", ({ w, h }) => w * h),
  Match.exhaustive
);

console.log(JSON.stringify({
  opt: Option.getOrElse(opt, () => 0),
  optNone,
  resOk: Result.isSuccess(resOk) ? resOk.success : null,
  resErr: Result.isSuccess(resErr) ? resErr.success : null,
  exitOk: Exit.isSuccess(exitOk) ? exitOk.value : null,
  chunk: Array.from(chunk),
  eqSame,
  eqDiff,
  hashSame,
  hmapSize: HashMap.size(hmap),
  hmapLookup,
  hsetSize: HashSet.size(hset),
  bd: BigDecimal.format(bdSum),
  secretHidden: !secretStr.includes("top-secret-token"),
  secretVal,
  durMs,
  areas: [area({ _tag: "Circle", r: 4 }), area({ _tag: "Rect", w: 5, h: 6 })]
}));
