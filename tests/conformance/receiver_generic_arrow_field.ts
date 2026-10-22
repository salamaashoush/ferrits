// An arrow with type parameters of its own, held by a field and taking the
// instance as its receiver, is typed again at each call's type arguments,
// as a generic method is: what the call hands over keeps its own type. A
// function stored over the field afterwards is what a call reaches, and a
// read of the field is the same function bound to the instance.
type Json = string | number | boolean | null | Json[] | { [key: string]: Json }

class Responder<Tag extends string> {
  sent = 0
  readonly tag: Tag
  constructor(tag: Tag) {
    this.tag = tag
  }
  json = <T extends Json | {}>(object: T, status?: number): string => {
    this.sent++
    return `${this.tag}#${this.sent} ${status ?? 200} ${JSON.stringify(object)}`
  }
}

class Quiet extends Responder<"quiet"> {
  constructor() {
    super("quiet")
  }
}

const name = process.argv.length > 9 ? "x" : "salama"
const r = new Responder("loud")
console.log(r.json({ hello: name }))
console.log(r.json([1, 2, 3], 201))
console.log(r.json({ nested: { name, list: [true, null] } }))
console.log(r.json("ashoush"))
const held = r.json
console.log(held({ held: name }), held === r.json)
const q = new Quiet()
console.log(q.json({ from: "base", sent: q.sent }))
r.json = (object, status) => `replaced ${status ?? "-"} ${JSON.stringify(object)}`
console.log(r.json({ hello: name }, 404), held({ still: "bound" }))
