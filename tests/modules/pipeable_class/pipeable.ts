export interface Pipeable { pipe<B>(f: (self: this) => B): B }
export const Prototype: Pipeable = {
  pipe(f: (self: any) => any) { return f(this) },
}
export const Class: new () => Pipeable = (function () {
  function PipeableBase() {}
  PipeableBase.prototype = Prototype
  return PipeableBase as any
})()
