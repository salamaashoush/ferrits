// A generic class's statics are the class's, one of each however many
// instantiations a program makes, and reachable through an import by name
// and through a namespace.
export class Emitter<T = number> {
  static defaultMaxListeners = 10;
  static made = 0;
  max: number;
  seen: T[] = [];
  constructor() {
    Emitter.made++;
    this.max = Emitter.defaultMaxListeners;
  }
}

export function made(): number {
  return Emitter.made;
}
