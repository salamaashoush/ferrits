// An interface the TypeScript library declares with a well-known symbol key,
// `Disposable`'s `[Symbol.dispose]`, is keyed the way a literal writing
// `[Symbol.dispose]` is.
function handle(): Disposable {
  return {
    [Symbol.dispose](): void {
      console.log("disposed");
    },
  };
}
const d = handle();
console.log(typeof d);
