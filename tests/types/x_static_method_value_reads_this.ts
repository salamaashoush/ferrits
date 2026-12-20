// ferrits-refuses: a static method that reads its class is not built as a value yet
// A static method read rather than called is the function with no receiver,
// and one whose body reads `this` throws in node where it does. The body
// that throws there is built for an instance method read off its object and
// not for a static one, so the read is refused by name.
export {};
class Tagged {
  static tag = "t";
  static describe(): string {
    return this.tag;
  }
}
const describe = Tagged.describe;
try {
  console.log(describe());
} catch (e) {
  console.log(e instanceof TypeError);
}
