class Base {
  private secret: number = 1;
  #internal: number = 0;
  private get reserved(): string { return "secret"; }
  protected hidden: number = 2;
  public visible: number = 3;
  protected method(): number { return 4; }
}
class Derived extends Base {
  public override hidden: number = 5;
  public override method(): number { return 6; }
}
const base: Omit<Base, never> = { visible: 7 };
const derived: Omit<Derived, never> = { visible: 8, hidden: 9, method: (): number => 10 };
class Parameters {
  constructor(private secret: string, protected hidden: number, public visible: boolean) {}
}
const parameters: Omit<Parameters, never> = { visible: true };
console.log(base.visible, derived.hidden, derived.method(), parameters.visible);
export {};
