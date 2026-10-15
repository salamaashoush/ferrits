interface Manifest {
  name: string;
  version: string;
  read?(n: number): number;
  bin?: Record<string, string>;
}
const doc: unknown = JSON.parse('{"name":"kleur","version":"4.1.5","extra":true}');
const view = doc as Manifest;
console.log(view.name, view.version, view.bin, typeof view.read);
const p: Promise<unknown> = Promise.resolve(JSON.parse('{"name":"a","version":"1"}'));
const m = (await p) as Manifest;
console.log(m.name, m.version);
const w = JSON.parse('{"name":"w","version":"2"}') as unknown as Manifest & { extra?: number };
w.version = "3";
w.extra = 4;
console.log(w.name, w.version, w.extra, JSON.stringify(w));
export {};
