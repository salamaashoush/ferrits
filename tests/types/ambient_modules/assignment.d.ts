declare module "assigned-types" {
  interface Hidden { hidden: number; }
  namespace Public {
    interface Entry { value: number; }
    type Box<T> = { item: T };
    namespace Nested { interface Text { value: string; } }
  }
  export = Public;
}
