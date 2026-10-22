// `name in value` through an interface asks whatever layout the value has,
// with the name known while compiling: a field it declares, one it may leave
// out, a property past its type, a class's field, a record's key, and one
// on the prototype for `in` but not for `Object.hasOwn`.
interface Init {
  method?: string
  body?: string
  window?: null
}
class Settings {
  method = "PUT"
  body?: string
}
function probe(label: string, init: Init) {
  console.log(label, "method" in init, "body" in init, "window" in init, "toString" in init,
    Object.hasOwn(init, "method"), Object.hasOwn(init, "toString"))
}
const name = process.argv.length > 9 ? "x" : "salama"
probe("written", { method: "POST", body: name })
probe("partial", { body: name })
probe("undefined", { method: undefined, window: null })
probe("class", new Settings())
const parsed = JSON.parse(`{"window":null,"extra":"ashoush"}`) as Init
probe("parsed", parsed)
const record: Record<string, string> = {}
record["method"] = name
probe("record", record)
