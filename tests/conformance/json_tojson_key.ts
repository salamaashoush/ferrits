class Money {
  cents: number;
  currency: string;
  constructor(cents: number, currency: string) {
    this.cents = cents;
    this.currency = currency;
  }
  toJSON() {
    return `${this.cents / 100} ${this.currency}`;
  }
}
class Keyed { toJSON(key: string) { return "at:" + key; } }
const when = new Date(Date.UTC(2026, 0, 2, 3, 4, 5, 6));
console.log(JSON.stringify({ price: new Money(1250, "EUR"), list: [new Money(5, "USD")], k: new Keyed(), when }));
console.log(JSON.stringify(new Money(99, "GBP")), JSON.stringify([new Keyed(), new Keyed()]), JSON.stringify(new Keyed()), JSON.stringify(when), JSON.stringify(new Date(NaN)));
const rec: Record<string, Keyed> = { first: new Keyed(), second: new Keyed() };
console.log(JSON.stringify(rec), JSON.stringify({ deep: { er: [[new Keyed()]] } }));
