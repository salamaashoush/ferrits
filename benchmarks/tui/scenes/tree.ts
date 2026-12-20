// not-in-conformance: `ferrits:tui` is this compiler's own surface.
//
// The tree, over a directory that was never on a disk. `load` is what makes
// that possible and is the whole of why `Tree` knows nothing about files: a
// scene that walked a real directory would record whatever was in it that day.
//
// Both icon sets are drawn, side by side. A Nerd Font glyph is one Private
// Use Area codepoint and measures one cell, so the two trees line up; a set
// that measured differently would put every label after it off by one, and
// that is the only thing here a screen would not show.
import {
  Block, BorderSet, Color, Constraint, Icons, Layout, Style, Surface, Terminal,
  Tree, TreeNode,
} from "ferrits:tui/widgets";

const t = new Terminal().open("off");
const out = process.stdout;

const FS = new Map<string, string[]>();
FS.set("project", ["src", "lib", "README.md", "Cargo.toml", "build.sh"]);
FS.set("project/src", ["main.rs", "parse.rs", "emit.rs", "tests"]);
FS.set("project/src/tests", ["basic.rs", "wide.rs"]);
FS.set("project/lib", ["tui", "core.ts"]);
FS.set("project/lib/tui", ["widgets.ts", "rope.ts", "syntax.ts"]);

function build(root: string, icons: Icons): Tree {
  const tree = new Tree(TreeNode.branch("project", "project"));
  tree.icons = icons;
  tree.load = (n: TreeNode): TreeNode[] => {
    const names = FS.get(n.key) ?? [];
    const dirs: TreeNode[] = [];
    const files: TreeNode[] = [];
    for (const name of names) {
      const path = `${n.key}/${name}`;
      if (FS.has(path)) dirs.push(TreeNode.branch(name, path));
      else files.push(TreeNode.leaf(name, path));
    }
    return dirs.concat(files);
  };
  return tree;
}

const ascii = build("project", Icons.ascii());
ascii.expand(ascii.root);
out.write(`rows after opening the root: ${ascii.rows}\n`);
ascii.selected = 1;
ascii.inward();
out.write(`right opens src: ${ascii.rows} rows, still on ${ascii.current?.label}\n`);
// Directories first and each half in name order, so row 4 is a file and
// not the fourth name the directory was listed in.
ascii.selected = 4;
ascii.inward();
out.write(`right on a leaf does nothing: ${ascii.rows} rows, on ${ascii.current?.label}\n`);
ascii.outward();
out.write(`left from a leaf goes up: on ${ascii.current?.label}\n`);
ascii.outward();
out.write(`left on an open branch closes it: ${ascii.rows} rows, on ${ascii.current?.label}\n`);
ascii.last();
out.write(`the last row: ${ascii.current?.label} key=${ascii.current?.key}\n`);
// A branch opened once is not loaded twice: `load` is asked when it is first
// opened and never again, which is what makes a directory of ten thousand
// entries cost nothing until somebody looks at it.
let asked = 0;
const counted = build("project", Icons.ascii());
counted.load = (n: TreeNode): TreeNode[] => {
  asked++;
  const names = FS.get(n.key) ?? [];
  const out2: TreeNode[] = [];
  for (const name of names) {
    const path = `${n.key}/${name}`;
    out2.push(FS.has(path) ? TreeNode.branch(name, path) : TreeNode.leaf(name, path));
  }
  return out2;
};
counted.expand(counted.root);
counted.collapse(counted.root);
counted.expand(counted.root);
out.write(`opened twice, loaded ${asked} time\n`);
counted.reload(counted.root);
counted.expand(counted.root);
out.write(`and reloaded: ${asked} times\n`);
out.write(`the width it wants: ${ascii.width()}\n`);

const nerd = build("project", Icons.nerd());
nerd.expand(nerd.root);
nerd.selected = 1;
nerd.inward();
nerd.selected = 4;
nerd.inward();
nerd.selected = 2;

t.draw((s: Surface) => {
  const cols = Layout.horizontal([Constraint.fill(1), Constraint.fill(1)])
    .spacing(1)
    .split(s.area);
  const left = Block.bordered().withSet(BorderSet.rounded()).withTitle(" ascii ")
    .withBorderStyle(Style.fore(Color.darkGrey));
  left.render(s.sub(cols[0]!));
  ascii.selected = 3;
  ascii.render(s.sub(left.inner(cols[0]!)));
  const right = Block.bordered().withSet(BorderSet.rounded()).withTitle(" nerd font ")
    .withBorderStyle(Style.fore(Color.darkGrey));
  right.render(s.sub(cols[1]!));
  nerd.render(s.sub(right.inner(cols[1]!)));
});
t.close();
