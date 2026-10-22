// A request's URL is what the URL parser makes of the input, as node's is,
// whether or not it was already written that way, and one that does not parse
// is a TypeError whose cause is the parser's.
const inputs = [
  "http://localhost/json/salama",
  "https://example.com/a/b?x=1&y=ashoush#top",
  "http://LOCALHOST/a/../b c",
  "HTTP://example.com:80/x/./y?q=1 2#h h",
  "https://example.com:443",
  "http://example.com",
  "http://127.1/",
  "http://0x7f.1/",
  "http://example.com/%2e/a/%2E%2E/b",
  "http://example.com/a\\b",
  "http://example.com/it's?it's#it's",
  "http://example.com/a?b?c#d#e",
  "http://xn--nxasmq6b.example/",
  "http://example.com./a",
  "http://example.com/[a]^{b}|`c`",
  "http://example.com/a#b?c",
  "http://example.com/./a",
  "http://example.com/a/.",
  "http://example.com/a/..?x",
  "http://example.com/a.b/.c/..d",
]
for (const input of inputs) console.log(new Request(input).url)
for (const input of ["nope", "/relative", "http://", "http://exa mple.com/", "http://salama:pw@example.com/", "http://ashoush@EXAMPLE.com/a/../"]) {
  try {
    new Request(input)
    console.log("parsed", input)
  } catch (e) {
    const err = e as Error
    const cause = err.cause as NodeJS.ErrnoException | undefined
    console.log(err.name, err.message, cause?.name, cause?.message, cause?.code)
  }
}
