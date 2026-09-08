// `const AnyOf = class AnyOf ... {}` binds a value and declares no type, so
// `interface AnyOf` beside it is the type that name means, exactly as `tsc`
// reads it. The two used to merge the way `class X {}` and `interface X {}`
// do, and every `AnyOf` in a type position was the class: a union of issues
// then held a class where its declaration wrote an interface, and `&` over
// it was refused.
interface IssueNode { readonly _tag: string }
interface AnyOf extends IssueNode { readonly _tag: "AnyOf"; readonly count: number }
interface Leaf extends IssueNode { readonly _tag: "Leaf"; readonly path: string }
type Issue = Leaf | AnyOf;
type WithInput = Issue & { readonly input: unknown };
const AnyOf = class AnyOfImpl { count: number; constructor(count: number) { this.count = count; } };
function show(i: WithInput): string {
  return i._tag === "AnyOf" ? `any:${i.count}:${String(i.input)}` : `leaf:${i.path}`;
}
const made = new AnyOf(2);
const items: WithInput[] = [{ _tag: "AnyOf", count: made.count, input: 1 }, { _tag: "Leaf", path: "p", input: 0 }];
console.log(items.map(show).join(" "));
