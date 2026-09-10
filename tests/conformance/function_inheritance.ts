function child(): number { return 7; }
const prototype = { value: 42, label: "prototype", read: (): number => 21 };
const returned = Object.setPrototypeOf(child, prototype);
console.log(returned === child, child(), (child as any).value, (child as any).label);
console.log(Object.hasOwn(child, "value"));
prototype.value = 43;
console.log((child as any).value);
(child as any).value = 99;
console.log((child as any).value, prototype.value, Object.hasOwn(child, "value"));
(child as any).value = undefined;
console.log((child as any).value, Object.hasOwn(child, "value"));

const view = child as any as { read(): number };
console.log(view.read());
Object.setPrototypeOf(child, { label: "replacement" });
console.log((child as any).label);
Object.setPrototypeOf(child, null);
console.log((child as any).label);

function parent(): void {}
function descendant(): void {}
(parent as any).answer = 42;
Object.setPrototypeOf(descendant, parent);
console.log((descendant as any).answer, Object.hasOwn(descendant, "answer"));
(parent as any).answer = 43;
console.log((descendant as any).answer);

const service = (function (): void {}) as any as { read(): number };
Object.setPrototypeOf(service, prototype);
console.log(service.read());
const dataService = (function (): void {}) as any as { value: number };
Object.setPrototypeOf(dataService, prototype);
console.log(dataService.value);

function recordTarget(): void {}
const record: Record<string, number> = { answer: 10 };
Object.setPrototypeOf(recordTarget, record);
console.log((recordTarget as any).answer);
record.answer = 11;
console.log((recordTarget as any).answer, (recordTarget as any).missing);

function cycle(): void {
  const closure = function (): number { return 1; };
  const parent = { ref: closure };
  Object.setPrototypeOf(closure, parent);
  console.log((closure as any).ref === closure);
}
cycle();
try {
  Object.setPrototypeOf(parent, descendant);
} catch (error) {
  console.log(error instanceof TypeError);
}
console.log((descendant as any).answer);

function install(value: any): void {
  Object.setPrototypeOf(recordTarget, value);
}
install(prototype);
console.log((recordTarget as any).value, (recordTarget as any).label);
prototype.value = 44;
console.log((recordTarget as any).value);
install(record);
console.log((recordTarget as any).answer);
install(parent);
console.log((recordTarget as any).answer);
try {
  Object.setPrototypeOf(parent, recordTarget as any);
} catch (error) {
  console.log(error instanceof TypeError);
}
install(null);
console.log((recordTarget as any).answer);
try {
  install(undefined);
} catch (error) {
  console.log(error instanceof TypeError);
}

function readRecord<T>(value: Record<string, T>): void {
  install(value);
  console.log((recordTarget as any).answer, (recordTarget as any).missing);
}
readRecord<string>({ answer: "record" });
readRecord<boolean>({ answer: false });
readRecord<number | undefined>({ answer: 1.75 });
readRecord<number | undefined>({ answer: undefined });
readRecord<boolean | null>({ answer: null });
readRecord<boolean | null>({ answer: true });
readRecord(structuredClone(record));
