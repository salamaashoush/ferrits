// tsc-rejects: TS7023
class CyclicMembers {
  get first() { return this.second; }
  get second() { return this.first; }
}
console.log(new CyclicMembers().first);
export {};
