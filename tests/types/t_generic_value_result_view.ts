interface Box<T> { value: T }
let last: Box<unknown> | undefined;
function make(): any {
  return (thunk: () => unknown) => {
    const result = { value: thunk() };
    last = result;
    return result;
  };
}
const sync: <T>(thunk: () => T) => Box<T> = make();
const no = sync(() => false);
const number = sync(() => 42);
const text = sync(() => "hello");
console.log(no.value, number.value, text.value);
text.value = "updated";
console.log(text === last, last?.value, text.value);
