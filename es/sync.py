"""Writing the ledger's counts into the documents that quote them.

`NEXT-ES2027.md` and `ROADMAP.md` both carry the numbers, and both went stale
the moment a member was built. Copying them by hand is how a document comes to
say what this one replaced was saying: something that was true once.

So the generator writes them. Each document holds one fenced block introduced
by the anchor line below, and everything between that block's fences is
replaced. The prose around it is left alone, which is the point: the sentences
are someone's and the numbers are the compiler's.
"""

# The line each document puts immediately before the block to rewrite.
ANCHOR = "<!-- ledger:counts -->"
FENCE = "```"


def block(counts, editions):
    """The text between the fences: the totals, then a line per edition."""
    rows = [
        f"{counts['built']:>4}  built",
        f"{counts['declared']:>4}  declared and refused by name",
        f"{counts['undeclared']:>4}  refused, and not in the API table at all",
        f"{counts['no-type']:>4}  on a type that does not exist here",
        f"{counts['unclear']:>4}  known to the checker, no probe could call them",
        f"{sum(counts.values()):>4}  members in all",
        "",
    ]
    for year in sorted(editions):
        built, total = editions[year]
        rows.append(f"ES{year}  {built:>4} of {total} built")
    return "\n".join(rows)


def into(path, counts, editions):
    """Rewrite one document's block. Answers whether it had one.

    Line by line rather than by regular expression. A non-greedy `.*?` between
    two fences looks right and is not: where the block is empty it runs past
    its own closing fence to the next one in the file, and the first run of
    this deleted 117 lines of `NEXT-ES2027.md` between the counts and the
    command list. The closing fence is the next line that is one, and saying
    exactly that is both shorter and safe.
    """
    with open(path) as fh:
        lines = fh.read().split("\n")
    try:
        at = lines.index(ANCHOR)
    except ValueError:
        return False

    opening = next((i for i in range(at + 1, len(lines))
                    if lines[i].strip() == FENCE), None)
    if opening is None:
        raise SystemExit(f"{path}: `{ANCHOR}` is there and no fenced block follows it")
    closing = next((i for i in range(opening + 1, len(lines))
                    if lines[i].strip() == FENCE), None)
    if closing is None:
        raise SystemExit(f"{path}: the block after `{ANCHOR}` is never closed")

    lines[opening + 1:closing] = block(counts, editions).split("\n")
    with open(path, "w") as fh:
        fh.write("\n".join(lines))
    return True
