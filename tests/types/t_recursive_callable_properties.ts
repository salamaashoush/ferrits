// A self reference in a named property sees the callable header, including
// when that header comes from a base declared later in the file.
interface Link extends Callable { next: Link | undefined; }
interface Callable { (n: number): number; }
const next: Link = Object.assign((n: number): number => n + 1, { next: undefined });
next.next = next;
function read(link: Link): number { return link.next!(1); }
console.log(read(next));
next.next = undefined;

interface GenericLink<T> {
  (value: T): T;
  next: GenericLink<T> | undefined;
}
const echo: GenericLink<string> = Object.assign((s: string): string => s + "!", { next: undefined });
echo.next = echo;
console.log(echo.next!("recursive"));
echo.next = undefined;

// Schema's Bottom/Rebuild pattern: inheriting a constructor must keep the
// derived declaration's identity in the recursively instantiated base.
interface Bottom<T, Rebuild> {
  new(_: never): {};
  readonly Rebuild: Rebuild;
  readonly Type: T;
}
interface TextSchema extends Bottom<string, TextSchema> {}
function view(value: TextSchema): Bottom<string, TextSchema> { return value; }
console.log("recursive constructor view");

// The recursive reference can also belong to an inherited generic header.
interface Model<T> extends Bottom<T, Model<T>> {}
function modelView<T>(value: Model<T>): Bottom<T, Model<T>> { return value; }
interface TextModel extends Model<string> { readonly Rebuild: TextModel; }
function textView(value: TextModel): Model<string> { return value; }
console.log("inherited generic constructor view");

interface InheritedLink<T> extends GenericCallable<T> { next: InheritedLink<T> | undefined; }
interface GenericCallable<T> { (value: T): T; }
const inherited: InheritedLink<number> = Object.assign((n: number): number => n * 2, { next: undefined });
inherited.next = inherited;
console.log(inherited.next!(7));
inherited.next = undefined;
