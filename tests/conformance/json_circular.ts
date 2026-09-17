interface Tree { name: string; kids: Tree[]; parent?: Tree | null }
const t: Tree = { name: "root", kids: [{ name: "a", kids: [{ name: "a1", kids: [] }] }, { name: "b", kids: [], parent: null }] };
console.log(JSON.stringify(t));
console.log(JSON.stringify(t, null, 2));
interface Node { name: string; next?: Node; list?: Node[] }
const a: Node = { name: "a" };
const b: Node = { name: "b", next: a };
a.next = b;
try { JSON.stringify(a); } catch (e) { console.log(e instanceof TypeError, (e as Error).message); }
const self: Node = { name: "s" };
self.next = self;
try { JSON.stringify({ top: self }); } catch (e) { console.log((e as Error).message); }
const viaList: Node = { name: "l", list: [] };
viaList.list!.push({ name: "m", next: viaList });
try { JSON.stringify(viaList); } catch (e) { console.log((e as Error).message); }
const c1: Node = { name: "1" }; const c2: Node = { name: "2", next: c1 }; const c3: Node = { name: "3", next: c2 }; const c4: Node = { name: "4", next: c3 }; const c5: Node = { name: "5", next: c4 };
c1.next = c5;
try { JSON.stringify(c5); } catch (e) { console.log((e as Error).message); }
const shared: Node = { name: "shared" };
console.log(JSON.stringify({ x: shared, y: shared, z: [shared, shared] }));
class Link {
  id: number;
  next: Link | null = null;
  constructor(id: number) {
    this.id = id;
  }
}
const l1 = new Link(1); const l2 = new Link(2); l1.next = l2;
console.log(JSON.stringify(l1));
l2.next = l1;
try { JSON.stringify(l1); } catch (e) { console.log((e as Error).message); }
console.log(JSON.stringify({ after: "still works" }));
