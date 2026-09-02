"""Running the compiler over a probe, and reading the answer.

Five verdicts, and the boundaries between them are what the ledger is for.

    built       the probe compiled
    declared    the API table names it and has not built it, which is
                `Lower::Todo` or `Lower::Refused`
    undeclared  refused, and not in the table at all: the compiler answers
                `has no method` or `is not supported` rather than a sentence
                somebody wrote for it
    no-type     the type it lives on does not exist here, so the member could
                not be reached to ask about. `Temporal.Duration.prototype.hours`
                is not an undeclared member, it is an absent type, and counting
                it as the first puts two hundred entries in the wrong column
    unclear     the checker knows the member and no probe could call it

The contract says an unsupported construct is a compile error naming it, and
every bucket here except `built` is such an error, so the contract holds across
the whole surface. What separates `declared` from `undeclared` is not whether a
program is told, it is whether anyone decided: a `Todo` carries a promise and a
place in `src/api/`, and `is not supported` is the compiler answering from the
absence of a line. Reducing `undeclared` is the working loop this project runs
on, and `declared` is where a member goes on the way to `built`.

One thing no probe here can see: a member this compiler accepts and implements
wrongly. That is `./test.sh` and `./conformance.sh`, and it is why every member
built for the first time needs an example beside it.
"""

import os
import subprocess
import tempfile

# The compiler's own words for a member it declares and has not built.
DECLARED = (
    "is declared and not built",
    "is declared but not implemented yet",
    "is declared and not implemented",
)

# ...and for one it has never heard of, which is the compiler answering from
# the absence of a line rather than from one somebody wrote.
UNDECLARED = (
    "has no method",
    "has no property",
    "has no member",
    "has no static",
    "is not supported",
    "are not supported",
    "is not a member of",
)

# ...and for a type that does not exist here at all, which is a different
# question from whether one of its members does.
NO_TYPE = (
    "is a type here rather than a value",
    "is not defined",
    "unknown class",
)

def first_error(text):
    return next((l.split("error: ")[-1].strip()
                 for l in text.splitlines() if "error: " in l), "")


RANK = {"built": 0, "declared": 1, "unclear": 2, "no-type": 3, "undeclared": 4}


def classify(text):
    """What the compiler's answer means.

    The first error only. A probe that fails early goes on to report what the
    failure left behind -- `new SuppressedError` is an unknown class, and the
    two reads after it are then properties of nothing -- and scanning the whole
    output picks up whichever pattern matched first rather than the reason.
    """
    text = first_error(text) or text
    if any(d in text for d in DECLARED):
        return "declared"
    if any(m in text for m in UNDECLARED):
        return "undeclared"
    if any(n in text for n in NO_TYPE):
        return "no-type"
    return "unclear"


class Checker:
    """`tsllvm check` over a source string, in a directory of its own."""

    def __init__(self, binary):
        self.binary = binary

    def __call__(self, source):
        """Answers `(ok, error text)` for one program."""
        with tempfile.TemporaryDirectory() as d:
            path = os.path.join(d, "probe.ts")
            with open(path, "w") as fh:
                fh.write(source)
            r = subprocess.run([self.binary, "check", path],
                               capture_output=True, text=True, timeout=120)
        text = r.stdout + r.stderr
        return r.returncode == 0 and "error:" not in text, text


def better(a, b):
    """The more informative of two verdicts.

    `declared` beats `undeclared`: one probe reaching the table's own refusal
    proves the member is declared, whatever the others made of their arguments.
    """
    if a is None:
        return b
    return a if RANK[a] <= RANK[b] else b
