// A name that binds nothing, read under `@ts-ignore`, throws node's
// `ReferenceError` where the read runs.
type FetchEventLike = { request: Request; respondWith(r: Response): void };
const fire = (): void => {
  // @ts-ignore
  addEventListener("fetch", (event: FetchEventLike): void => {
    event.respondWith(new Response(event.request.url));
  });
};
console.log("before");
try {
  fire();
} catch (e) {
  console.log((e as Error).name, (e as Error).message);
}
console.log("after");
export {};
