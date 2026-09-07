class ResultChain {
  get first() { return this.second; }
  get second() { return this.third; }
  get third() { return this.fourth; }
  get fourth() { return this.fifth; }
  get fifth() { return this.sixth; }
  get sixth() { return this.seventh; }
  get seventh() { return this.eighth; }
  get eighth() { return "settled"; }
  firstMethod() { return this.secondMethod(); }
  secondMethod() { return this.thirdMethod(); }
  thirdMethod() { return this.fourthMethod(); }
  fourthMethod() { return this.fifthMethod(); }
  fifthMethod() { return this.sixthMethod(); }
  sixthMethod() { return this.seventhMethod(); }
  seventhMethod() { return this.eighthMethod(); }
  eighthMethod() { return 42; }
}
class ResultChild extends ResultChain {}
class ResultGrandchild extends ResultChild {}
class ResultOverride extends ResultChild {
  override get eighth() { return "override"; }
  override eighthMethod() { return 99; }
}
class ResultHolder {
  result = new ResultGrandchild().first;
  get label() { return this.result; }
}
function show(value: ResultChain): void {
  console.log(value.first, value.firstMethod());
}
show(new ResultChain());
show(new ResultChild());
show(new ResultGrandchild());
show(new ResultOverride());
console.log(new ResultHolder().label);
let total = 0;
for (let i = 0; i < 1000; i++) {
  const value = new ResultGrandchild();
  total += value.first.length + value.firstMethod();
}
console.log(total);
export {};
