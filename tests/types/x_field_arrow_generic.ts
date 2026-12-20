// ferrits-refuses: narrowing this generic array result requires a shared view

class Store {
  wrap = <T>(v: T): T[] => [v];
}

console.log(new Store().wrap(1));
