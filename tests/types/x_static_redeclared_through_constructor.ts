// A value typed as a base's constructor may be a subclass that declares the
// static again, which answers differently from the base's: which class the
// value is decides whose is read.
class Base {
  static tag = "base";
}
class Sub extends Base {
  static override tag = "sub";
}
function read(c: typeof Base): string {
  return c.tag;
}
console.log(read(Base), read(Sub));
