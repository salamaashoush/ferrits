class GenericHolder<T> {
  values = new Array<T>();
  get count() { return this.values.length; }
  first(value: T) { return value; }
}
const words = new GenericHolder<string>();
words.values.push("word");
const numbers = new GenericHolder<number>();
numbers.values.push(42);
console.log(words.count, words.first("test"), numbers.count, numbers.first(7));
class StringHolder extends GenericHolder<string> {}
class DeepStringHolder extends StringHolder {}
class OverrideHolder extends StringHolder {
  override values = ["own", "values"];
}
const child = new DeepStringHolder();
child.values.push("inherited");
console.log(child.count, child.values[0], new OverrideHolder().count);
class NestedHolder<T> {
  nested = new GenericHolder<T>();
  put(value: T) { this.nested.values.push(value); return this.nested.count; }
}
const nested = new NestedHolder<string>();
console.log(nested.put("nested"), nested.nested.values[0]);
let total = 0;
for (let i = 0; i < 1000; i++) {
  const holder = new DeepStringHolder();
  holder.values.push(String(i));
  total += holder.count + holder.values[0]!.length;
}
console.log(total);
export {};
