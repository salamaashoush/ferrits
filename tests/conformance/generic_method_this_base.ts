// A method with a type parameter bounded by its own class, on a class whose
// base has a method answering `this`. The bound written inside the class is
// the class's own declared type, and the argument is checked against it with
// the argument as its `this`: `D` is the subclass handed in, not the bound.
class Emitter<T = number> {
  value?: T;
  on(_name: string): this {
    return this;
  }
}

class Stream extends Emitter<number> {
  pipe<D extends Stream>(dest: D): D {
    return dest;
  }
}

class Sink extends Stream {
  tag = "sink";
}

class Source extends Stream {
  override pipe<D extends Stream>(dest: D): D {
    console.log("source pipes");
    return dest;
  }
}

const sink = new Sink();
console.log(new Stream().pipe(sink).tag);
console.log(new Source().pipe(new Sink()).on("x").tag);
