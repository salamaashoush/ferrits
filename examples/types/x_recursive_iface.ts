interface Chain { next?: Chain; n: number }
function depth(c: Chain): number {
  let d = 1;
  let cur = c.next;
  while (cur !== undefined) { d += 1; cur = cur.next; }
  return d;
}
console.log(depth({ n: 1, next: { n: 2 } }));
