// An `unknown` where a type is wanted, which is what `any` lets a program
// write everywhere and `tsc` takes without a word. Here it is the read
// `x as T` makes: the cell is tested for the member the type names, a
// described box for the type it holds, and the program stops on a value
// that is not it. A record of `any` read by name is the same read.
class Box { readonly n: number; constructor(n: number) { this.n = n } }
function loose(args: Record<string, any> | undefined): string {
  const message: string | undefined = args?.message
  const count: number = args?.count ?? 0
  const box: Box | undefined = args?.box
  const flag: boolean = args?.flag ?? false
  return `${message} ${count} ${box?.n} ${flag}`
}
console.log(loose({ message: "hi", count: 2, box: new Box(4), flag: true }))
console.log(loose(undefined))
const any1: any = "text"
const s: string = any1
const xs: number[] = [1, 2] as any
console.log(s.toUpperCase(), xs.length)
