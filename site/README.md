# The site

The marketing site and the rendered documentation, built with Astro to static
files. Astro rather than Next.js, which scriptc's docs use, because this is a
content site with one interactive page (the compatibility filter) and no
server: Astro renders every page to HTML at build time, ships no framework
runtime for a page that has no island, reads the repository's own markdown in
place through a content collection, and costs the repository one dependency
plus two font packages. The reference projects' sites were read from their
repositories before this was decided.

## What is generated

Every status on the compatibility pages comes from `src/data/ledger.json`,
which `just ledger` (`cargo gate ledger`) writes by probing the compiler; the
pages carry no hand-typed status, and the `ledger` gate group fails `just
ready` when that file stops being what the compiler answers. The design pages
under `/docs/` and the roadmap render `../docs/design/*.md` and
`../docs/roadmap.md` as they are, with links between the documents rewritten
to pages at build time. The benchmark tables are copied from the repository's
`README.md`, which is where the benchmark scripts write their numbers.

## Building

```
bun install
bun run build       # writes dist/
bun run dev         # serves on a local port with reload
```

`bun run build` has to finish with no warnings. The `site` group in the gate
runs it, so `just ready` holds the site to that.

## Layout

```
astro.config.mjs        site url, the markdown link rewriter, the two Shiki themes
src/content.config.ts   the collections over ../docs/design and ../docs
src/data/ledger.json    written by `just ledger`; do not edit
src/lib/ledger.ts       the JSON's shape, grouping and spelling
src/layouts/Base.astro  head, header, theme toggle, footer
src/styles/global.css   one stylesheet: the palette in light and dark, the type pairing
src/components/         the logo mark, the verdict badge, a group of rows, a proportion bar
src/pages/              one file per page; compatibility/[realm] is one page per realm
```

The type pairing is Inter Variable for text and JetBrains Mono Variable for
code, both vendored through fontsource so the site makes no request to a font
service. The palette is two sets of custom properties on `:root`, switched by
`data-theme`, which a script sets from `localStorage` or the system preference
before the first paint.
