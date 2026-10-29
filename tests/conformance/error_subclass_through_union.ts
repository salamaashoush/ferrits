// An error of a class under `Error`, held where the type says `Error` or a
// structural type beside it: `instanceof` and `in` ask the object, and a
// narrowing by a name the base class lacks reaches the subclass's members
// through a view of the object, whether the type names a method or a
// property holding a function.
class HttpErr extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
  getResponse(): string {
    return "res " + this.status;
  }
}
interface HasMethod { getResponse(): string }
interface HasProperty extends Error { getResponse: () => string }

function byMethod(err: Error | HasMethod): string {
  if ("getResponse" in err) return err.getResponse();
  return "plain " + (err as Error).message;
}
function byProperty(err: Error | HasProperty): string {
  if ("getResponse" in err) return err.getResponse();
  return "plain " + err.message;
}
function classify(err: Error | HasMethod): string {
  return `${err instanceof HttpErr} ${err instanceof Error} ${"getResponse" in err}`;
}

async function run(f: () => Promise<void>) {
  try {
    await f();
  } catch (e) {
    console.log(e instanceof HttpErr, e instanceof Error, byMethod(e as Error), byProperty(e as Error));
  }
}
await run(async () => { throw new HttpErr(418, "teapot"); });
await run(async () => { throw new Error("bad"); });

try {
  throw new HttpErr(403, "no");
} catch (e) {
  if (e instanceof Error) console.log(classify(e), byProperty(e));
}

const held: Error = new HttpErr(1, "x");
console.log("getResponse" in held, held instanceof HttpErr, "toString" in held, "status" in held);
const direct = new HttpErr(2, "y");
console.log("getResponse" in direct, classify(direct), classify(new Error("z")));

type OnError = (err: Error | HasMethod, attempt: number) => string;
class App {
  errorHandler: OnError = () => "default";
  onError(h: OnError) {
    this.errorHandler = h;
  }
  run(f: () => void): string {
    try {
      f();
      return "ok";
    } catch (err) {
      if (err instanceof Error) return this.errorHandler(err, 1);
      throw err;
    }
  }
}
const app = new App();
app.onError((err) => classify(err));
console.log(app.run(() => { throw new HttpErr(1, "x"); }));
export {};
