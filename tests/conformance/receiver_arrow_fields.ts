// An arrow a field holds that reads only the instance takes it as its
// receiver: a call through the field is the body called with the object, and
// the field holds the function bound to it once something reads it, with the
// arrow's own name and length, one identity per instance, and a function
// stored over it after that is what a call reaches.
class Ctx {
  n = 1
  #status = 200
  text = (s: string): string => `${s}:${this.n}:${this.#status}`
  status = (code: number): void => { this.#status = code }
  get code() { return this.#status }
}
const c = new Ctx()
c.status(404)
console.log(c.text("a"), c.code)
const t = c.text
console.log(t("b"), t === c.text, new Ctx().text === c.text, c.text("x"))
const st = c.status
st(201)
console.log(c.text("c"), typeof c.text, c.text.length)
c.text = (s: string) => `replaced ${s}`
console.log(c.text("d"), t("e"))
console.log(Object.keys(new Ctx()), JSON.stringify(new Ctx()))
console.log(new Ctx())
