class Acct {
  private balance = 0;
  protected owner = "me";
  deposit(n: number): number { this.balance += n; return this.balance; }
  who(): string { return this.owner; }
}
const a = new Acct();
console.log(a.deposit(5), a.who());
