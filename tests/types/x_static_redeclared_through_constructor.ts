// tsllvm-refuses: reading a static through a value whose class is not known is not built yet
// A value typed as a base's constructor may be a subclass that declares the
// static again, which would answer differently from the base's; the value
// carries no statics, so this is refused rather than read as the base's.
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
