// not-in-conformance: `ferrits:tui` is this compiler's own surface.
//
// The terminal inside a terminal, over bytes written down here rather than
// bytes a child produced. That is the whole reason `vt.ts` opens nothing: a
// scene that spawned a shell would record that machine's hostname, that
// shell's prompt and whatever the timing was, and would be a golden file that
// never matched twice.
//
// What this pins is the state machine, none of which a screen shows: which
// line a scroll region moves, what the alternate screen hides and gives back,
// where a wide glyph puts the cursor, and the answer to a cursor report --
// something that asks for one and never hears back waits for ever.
import {
  Block, BorderSet, Color, Constraint, Layout, Rect, Style, Surface, Terminal,
} from "ferrits:tui/widgets";
import { VtScreen, keyBytes } from "ferrits:tui/editor";
import { Event } from "ferrits:tui/widgets";

const t = new Terminal().open("off");
const out = process.stdout;

function row(v: VtScreen, y: number): string {
  let s = "";
  for (let x = 0; x < v.cols; x++) s += v.cell(x, y);
  return s.trimEnd();
}
function say(what: string, got: string): void {
  out.write(`${what.padEnd(22)} ${JSON.stringify(got)}\n`);
}

const v = new VtScreen(20, 5);
v.write("hello\r\nworld");
say("plain", row(v, 0) + "|" + row(v, 1));
v.write("\x1b[3;5Hat 3,5");
say("cursor position", row(v, 2));
v.write("\x1b[2;1Habc\x1b[2;2H\x1b[1@X");
say("insert a character", row(v, 1));
v.write("\x1b[2;1H\x1b[2P");
say("delete two", row(v, 1));
v.write("\x1b[2K\x1b[2;1Hwide 中文 tail");
say("a wide glyph", row(v, 1));
out.write(`the cell after 中 is the empty one: ${v.cell(6, 1) === ""}\n`);
v.write("\x1b[6n");
say("a cursor report", v.takeReply());
v.write("\x1b]0;a title\x07");
say("the title", v.title);

// Scrolling, and the scrollback that only a full-screen region keeps.
const s = new VtScreen(10, 3);
s.write("one\r\ntwo\r\nthree\r\nfour");
say("scrolled", `${row(s, 0)}|${row(s, 1)}|${row(s, 2)}`);
say("history", s.scrollback[0]!.join("").trimEnd());
s.write("\x1b[?1049h");
say("the alternate screen", row(s, 0));
s.write("alt");
s.write("\x1b[?1049l");
say("and back", row(s, 2));

// A scroll region, which is how a program keeps a status line still.
const r = new VtScreen(6, 4);
r.write("a\r\nb\r\nc\r\nd\x1b[2;3r\x1b[3;1H\r\nX");
say("region 2..3 scrolled", `${row(r, 0)}|${row(r, 1)}|${row(r, 2)}|${row(r, 3)}`);

// And what a key becomes on the way to a child, which is the half that fails
// quietly: a shell that never sees `\r` for enter looks like it has hung.
function bytes(name: string, ch: string, mods: number): string {
  return keyBytes(new Event("key", name, ch, "", 0, 0, mods), false);
}
out.write(
  `enter=${JSON.stringify(bytes("enter", "", 0))} tab=${JSON.stringify(bytes("tab", "", 0))} ` +
    `backspace=${JSON.stringify(bytes("backspace", "", 0))} ` +
    `ctrl-c=${JSON.stringify(bytes("c", "c", 2))} ctrl-a=${JSON.stringify(bytes("a", "a", 2))} ` +
    `alt-b=${JSON.stringify(bytes("b", "b", 1))} up=${JSON.stringify(bytes("up", "", 0))}\n`,
);

// The frame: a screen full of colour and attributes, drawn as runs.
const screen = new VtScreen(70, 14);
screen.write("\x1b[1;36m$\x1b[0m ls --color\r\n");
screen.write("\x1b[1;34msrc\x1b[0m  \x1b[1;32mbuild.sh\x1b[0m  README.md  \x1b[38;5;208mnotes.txt\x1b[0m\r\n");
screen.write("\x1b[1;36m$\x1b[0m \x1b[4munderlined\x1b[24m \x1b[3mitalic\x1b[23m \x1b[7mreverse\x1b[27m \x1b[2mdim\x1b[22m\r\n");
screen.write("\x1b[38;2;220;80;80mtruecolor\x1b[0m on \x1b[48;2;30;40;60m a background \x1b[0m\r\n");
screen.write("\x1b[1;36m$\x1b[0m 中文 wide, é combining, and a family \u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}\r\n");
screen.write("\x1b[1;36m$\x1b[0m ");

t.draw((sf: Surface) => {
  const rows = Layout.vertical([Constraint.length(16), Constraint.fill(1)]).split(sf.area);
  const block = Block.bordered()
    .withSet(BorderSet.rounded())
    .withTitle(" a child's screen ")
    .withBorderStyle(Style.fore(Color.darkGrey));
  block.render(sf.sub(rows[0]!));
  const inner = block.inner(rows[0]!);
  screen.render(sf.sub(inner), 0);
  const at = screen.cursorAt(inner, 0);
  sf.sub(rows[1]!).text(
    0,
    0,
    ` cursor ${at[0]},${at[1]}   ${screen.cols}x${screen.rows}   alternate=${screen.onAlternate}`,
    Style.fore(Color.grey),
  );
});
t.close();
