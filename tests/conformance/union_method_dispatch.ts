class TextResult {
 readonly kind: "text" = "text";
 prefix: string = "text:";
 result(value: number = 3): string { return this.prefix + String(value); }
 toString(): string { return this.prefix; }
}
class NumberResult {
 readonly kind: "number" = "number";
 offset: number = 10;
 result(value: number = 3): number { return this.offset + value; }
 toString(): string { return String(this.offset); }
}
let receivers = 0;
let argumentsRead = 0;
function receiver(text: boolean): TextResult | NumberResult {
 receivers += 1;
 return text ? new TextResult() : new NumberResult();
}
function argument(): number { argumentsRead += 1; return 5; }
console.log(receiver(true).result(argument()), receiver(false).result(argument()));
console.log(receiver(true).result(), receiver(false).result());
console.log(receivers, argumentsRead);
class First { toString(): string { return "first"; } }
class Second { toString(): string { return "second"; } }
class Wrapper {
 cause: First | Second;
 constructor(cause: First | Second) { this.cause = cause; }
 get message() { return this.cause.toString(); }
}
console.log(new Wrapper(new First()).message, new Wrapper(new Second()).message);
let totalLength = 0;
for (let i = 0; i < 1000; i++) totalLength += receiver(i % 2 === 0).toString().length;
console.log(totalLength);

class Optional { run(n: number = 7): number { return n + 1; } }
class RequiredArgs { run(n: number): number { return n + 2; } }
function arity(value: Optional | RequiredArgs): number { return value.run(3); }
console.log(arity(new Optional()), arity(new RequiredArgs()));
class RestA { run(...values: number[]): number { return values.length; } }
class RestB { run(...values: number[]): number { return values.length + 1; } }
function rest(value: RestA | RestB): number { return value.run(1, 2, 3); }
console.log(rest(new RestA()), rest(new RestB()));
class VoidA { run(): void { console.log("voidA"); } }
class VoidB { run(): void { console.log("voidB"); } }
function empty(value: VoidA | VoidB): void { value.run(); }
empty(new VoidA()); empty(new VoidB());

export {};
