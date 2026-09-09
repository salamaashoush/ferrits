interface View { readonly x: number; readonly y?: string }
class Source { readonly x = 1; }
function read(value: View): string { return `${value.x}:${value.y ?? "missing"}`; }
const view: View = new Source();
console.log(read(view), view.y, read({ x: 2, y: "present" }));
