// `x instanceof Blob` rules the blob out on the branch that failed, as it
// does for a class, where the rest of the sum is a view: the view may hold
// anything else, and it stays.
interface Drawable { draw(): string }
class Pic implements Drawable { draw(): string { return "pic"; } }
function show(x: Blob | Drawable): string {
  if (x instanceof Blob) return "blob " + x.size;
  return x.draw();
}
console.log(show(new Blob(["abc"])), show(new Pic()));
