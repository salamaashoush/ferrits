export declare namespace Definitions {
  namespace Types { type Wrap<T> = { value: T }; }
  namespace Inner {
    interface Holder<Types> { data: Types.Wrap<Types>; }
  }
}
