// An object a method of a generic class builds and hands to a constructor
// that only reads it lives in that method's frame, under every instance of
// the class, and so does one a private method builds. A literal one instance
// keeps and another does not goes on the heap for both.
type Options<E> = {
  path?: string
  env?: E
  size?: number
}

class Holder<E> {
  path: string
  env: E | undefined
  constructor(options?: Options<E>) {
    this.path = "/"
    if (options) {
      this.path = options.path ?? "/"
      this.env = options.env
    }
  }
}

class Router<E> {
  #prefix: string
  constructor(prefix: string) {
    this.#prefix = prefix
  }
  #make(path: string, env: E): Holder<E> {
    return new Holder<E>({ path: `${this.#prefix}${path}`, env, size: path.length })
  }
  dispatch(path: string, env: E): string {
    const h = this.#make(path, env)
    const again = new Holder<E>({ path: h.path.toUpperCase(), env: h.env, size: 0 })
    return `${h.path} ${again.path} ${String(again.env)}`
  }
  keep(path: string, env: E): number {
    const options: Options<E> = { path: `${path}!`, env, size: 1 }
    kept.push(options)
    return new Holder<E>(options).path.length + kept.length
  }
}

const kept: object[] = []
const name = process.argv.length > 9 ? "x" : "salama"
const a = new Router<string>("/a")
const b = new Router<{ who: string }>("/b")
for (let i = 0; i < 3; i++) {
  console.log(a.dispatch(`/${name}${i}`, "ashoush"), b.dispatch(`/${i}`, { who: name }), a.keep(name, "x"), b.keep(name, { who: "y" }))
}
