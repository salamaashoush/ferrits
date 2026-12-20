// A tree, and the glyphs it is drawn with.
//
// Everything a file explorer, an outline or a settings pane needs, and nothing
// about files: what a node is and what its children are is the program's, and
// `load` is where it says. That is what lets a recorded scene drive the same
// widget over a directory that was never on a disk.
//
// **Lazily flattened.** A tree is drawn as the rows it is expanded to, and
// working those out is a walk of the whole tree. Doing it per frame is a walk
// per frame for a shape that changes when somebody presses a key, so the rows
// are worked out when the shape changes and kept until it does.
import { widthOf } from "ferrits:tui";
import { Rect } from "./geometry.ts";
import { Color, Style } from "./style.ts";
import { Surface } from "./surface.ts";
import { Event } from "./surface.ts";

/// One node. A branch is a node that can have children, which is not the same
/// as one that has them: an empty directory is still a directory.
export class TreeNode {
  /// What is drawn.
  label: string;
  /// What the program knows it by: a path, an id, a key into its own table.
  key: string;
  branch: boolean;
  expanded: boolean;
  children: TreeNode[];
  /// Whether `load` has been asked for this node's children yet, which is what
  /// makes a directory of ten thousand entries cost nothing until it is opened.
  loaded: boolean;
  /// Drawn before the label, or the empty string. One cell for a Nerd Font
  /// glyph, which measures as one because `widthOf` is the walk that draws.
  icon: string;
  style: Style | undefined;
  iconStyle: Style | undefined;

  constructor(label: string, key: string, branch: boolean) {
    this.label = label;
    this.key = key;
    this.branch = branch;
    this.expanded = false;
    this.children = [];
    this.loaded = !branch;
    this.icon = "";
    this.style = undefined;
    this.iconStyle = undefined;
  }

  static leaf(label: string, key: string): TreeNode {
    return new TreeNode(label, key, false);
  }
  static branch(label: string, key: string): TreeNode {
    return new TreeNode(label, key, true);
  }

  withIcon(icon: string): TreeNode {
    this.icon = icon;
    return this;
  }
  withStyle(style: Style): TreeNode {
    this.style = style;
    return this;
  }
}

/// The glyphs a tree is drawn with.
///
/// Two sets, because a Nerd Font is not a given: a terminal without one draws
/// every icon as a replacement box, which is worse than no icon at all. The
/// widths are what `tb_cluster_next` says, so an icon in the Private Use Area
/// takes one cell and the layout is right either way.
export class Icons {
  readonly folder: string;
  readonly folderOpen: string;
  readonly file: string;
  readonly arrowClosed: string;
  readonly arrowOpen: string;
  readonly branch: string;
  readonly last: string;
  readonly line: string;
  readonly space: string;
  readonly byExtension: Map<string, string>;

  constructor(
    folder: string,
    folderOpen: string,
    file: string,
    arrowClosed: string,
    arrowOpen: string,
    branch: string,
    last: string,
    line: string,
    byExtension: Map<string, string>,
  ) {
    this.folder = folder;
    this.folderOpen = folderOpen;
    this.file = file;
    this.arrowClosed = arrowClosed;
    this.arrowOpen = arrowOpen;
    this.branch = branch;
    this.last = last;
    this.line = line;
    this.space = "   ";
    this.byExtension = byExtension;
  }

  /// The glyph for a file name, by its extension.
  of(name: string): string {
    const dot = name.lastIndexOf(".");
    if (dot < 0) return this.file;
    return this.byExtension.get(name.slice(dot + 1)) ?? this.file;
  }

  /// Nerd Font glyphs. Every one is a single Private Use Area codepoint and
  /// measures as one cell.
  static nerd(): Icons {
    const by = new Map<string, string>();
    by.set("ts", "\u{e628}");
    by.set("tsx", "\u{e628}");
    by.set("js", "\u{e781}");
    by.set("json", "\u{e60b}");
    by.set("rs", "\u{e7a8}");
    by.set("c", "\u{e61e}");
    by.set("h", "\u{e61e}");
    by.set("md", "\u{e73e}");
    by.set("sh", "\u{f489}");
    by.set("toml", "\u{e6b2}");
    by.set("lock", "\u{f023}");
    by.set("wasm", "\u{e6a1}");
    return new Icons(
      "\u{e5ff}", "\u{e5fe}", "\u{f4a5}", "\u{f0da}", "\u{f0d7}",
      "├─ ", "└─ ", "│  ", by,
    );
  }

  /// The same tree where there is no Nerd Font, which is most terminals until
  /// somebody installs one.
  static ascii(): Icons {
    return new Icons("", "", "", ">", "v", "├─ ", "└─ ", "│  ", new Map<string, string>());
  }
}

/// A flattened row: the node, how deep it is, and the guides to its left.
class Row {
  node: TreeNode;
  depth: number;
  /// One per level above this one: whether that level still has a sibling
  /// below, which is what decides `│` from a blank.
  trail: boolean[];
  last: boolean;

  constructor(node: TreeNode, depth: number, trail: boolean[], last: boolean) {
    this.node = node;
    this.depth = depth;
    this.trail = trail;
    this.last = last;
  }
}

export class Tree {
  root: TreeNode;
  /// Which row is selected, and the first one on screen.
  selected: number;
  offset: number;
  icons: Icons;
  style: Style;
  branchStyle: Style;
  guideStyle: Style;
  highlight: Style;
  iconStyle: Style;
  /// Whether the root itself is drawn. An explorer usually shows it; an
  /// outline usually does not.
  showRoot: boolean;
  /// Children of a branch that is being opened for the first time. Answering
  /// nothing is allowed and means the branch is empty.
  load: (node: TreeNode) => TreeNode[];

  #rows: Row[];
  /// Bumped whenever the shape changes, so the flattening is done once per
  /// change and not once per frame.
  #revision: number;
  #flattened: number;
  #area: Rect;

  constructor(root: TreeNode) {
    this.root = root;
    this.selected = 0;
    this.offset = 0;
    this.icons = Icons.ascii();
    this.style = Style.none();
    this.branchStyle = Style.fore(Color.cyan);
    this.guideStyle = Style.fore(Color.darkGrey);
    this.highlight = Style.fore(Color.black).on(Color.cyan);
    this.iconStyle = Style.fore(Color.yellow);
    this.showRoot = true;
    this.load = (_node: TreeNode) => [];
    this.#rows = [];
    this.#revision = 1;
    this.#flattened = 0;
    this.#area = new Rect(0, 0, 0, 0);
  }

  /// Something about the shape changed and the rows have to be worked out
  /// again. Expanding, collapsing and reloading all call this; a caller that
  /// edits `children` directly has to.
  touch(): void {
    this.#revision++;
  }

  get rows(): number {
    this.#flatten();
    return this.#rows.length;
  }

  node(i: number): TreeNode | undefined {
    this.#flatten();
    return this.#rows[i]?.node;
  }

  get current(): TreeNode | undefined {
    return this.node(this.selected);
  }

  #flatten(): void {
    if (this.#flattened === this.#revision) return;
    this.#rows = [];
    if (this.showRoot) {
      this.#rows.push(new Row(this.root, 0, [], true));
      if (this.root.expanded) this.#walk(this.root, 1, []);
    } else {
      this.#walk(this.root, 0, []);
    }
    this.#flattened = this.#revision;
    if (this.selected >= this.#rows.length) this.selected = Math.max(0, this.#rows.length - 1);
  }

  #walk(node: TreeNode, depth: number, trail: boolean[]): void {
    const kids = node.children;
    for (let i = 0; i < kids.length; i++) {
      const child = kids[i]!;
      const last = i === kids.length - 1;
      this.#rows.push(new Row(child, depth, trail, last));
      if (child.branch && child.expanded) {
        const deeper = trail.concat([!last]);
        this.#walk(child, depth + 1, deeper);
      }
    }
  }

  // ------------------------------------------------------------- moving

  move(by: number): void {
    this.#flatten();
    const n = this.#rows.length;
    if (n === 0) return;
    this.selected = Math.max(0, Math.min(n - 1, this.selected + by));
  }

  first(): void {
    this.selected = 0;
  }

  last(): void {
    this.#flatten();
    this.selected = Math.max(0, this.#rows.length - 1);
  }

  /// Open a branch, asking for its children the first time.
  expand(node: TreeNode): void {
    if (!node.branch) return;
    if (!node.loaded) {
      node.children = this.load(node);
      node.loaded = true;
    }
    node.expanded = true;
    this.touch();
  }

  collapse(node: TreeNode): void {
    if (!node.branch || !node.expanded) return;
    node.expanded = false;
    this.touch();
  }

  toggle(node: TreeNode): void {
    if (node.expanded) this.collapse(node);
    else this.expand(node);
  }

  /// Closed and forgotten, so the next open asks for the children again. What
  /// a refresh is.
  reload(node: TreeNode): void {
    node.children = [];
    node.loaded = !node.branch;
    this.touch();
  }

  /// Left on an open branch closes it; on anything else it goes to the parent,
  /// which is what every tree does and what going nowhere would not.
  outward(): void {
    this.#flatten();
    const row = this.#rows[this.selected];
    if (row === undefined) return;
    if (row.node.branch && row.node.expanded) {
      this.collapse(row.node);
      return;
    }
    for (let i = this.selected - 1; i >= 0; i--) {
      if (this.#rows[i]!.depth < row.depth) {
        this.selected = i;
        return;
      }
    }
  }

  /// Right on a closed branch opens it, and on an open one steps into it.
  inward(): void {
    this.#flatten();
    const row = this.#rows[this.selected];
    if (row === undefined || !row.node.branch) return;
    if (!row.node.expanded) {
      this.expand(row.node);
      return;
    }
    if (row.node.children.length > 0) this.selected++;
  }

  /// Which row a position is over, or -1.
  rowAt(area: Rect, x: number, y: number): number {
    if (!area.contains(x, y)) return -1;
    this.#flatten();
    const i = y - area.y + this.offset;
    return i < this.#rows.length ? i : -1;
  }

  /// The default bindings, which are a program's to use or not.
  onKey(e: Event): boolean {
    if (!e.isKey) return false;
    const k = e.name;
    const ch = e.ch;
    if (k === "up" || ch === "k") {
      this.move(-1);
      return true;
    }
    if (k === "down" || ch === "j") {
      this.move(1);
      return true;
    }
    if (k === "left" || ch === "h") {
      this.outward();
      return true;
    }
    if (k === "right" || ch === "l") {
      this.inward();
      return true;
    }
    if (k === "home" || ch === "g") {
      this.first();
      return true;
    }
    if (ch === "G") {
      this.last();
      return true;
    }
    if (k === "pageup") {
      this.move(-10);
      return true;
    }
    if (k === "pagedown") {
      this.move(10);
      return true;
    }
    if (ch === "R") {
      const at = this.current;
      if (at !== undefined) this.reload(at);
      return true;
    }
    // `enter` and `space` are not handled: opening a file is the program's and
    // swallowing them would leave nowhere to say so.
    return false;
  }

  /// A press selects, and a press on a branch toggles it. Answers whether it
  /// was used; what a chosen leaf means is still the caller's.
  onMouse(e: Event, area: Rect): boolean {
    if (!e.isMouse) return false;
    if (e.isWheel) {
      if (!area.contains(e.x, e.y)) return false;
      this.move(e.wheel * 3);
      return true;
    }
    if (!e.isPress) return false;
    const i = this.rowAt(area, e.x, e.y);
    if (i < 0) return false;
    this.selected = i;
    const node = this.#rows[i]!.node;
    if (node.branch) this.toggle(node);
    return true;
  }

  // ------------------------------------------------------------ drawing

  render(s: Surface): void {
    this.#area = s.area;
    if (s.area.empty) return;
    this.#flatten();
    const h = s.area.h;
    // Scroll by the least that keeps the selection on screen.
    if (this.selected < this.offset) this.offset = this.selected;
    if (this.selected >= this.offset + h) this.offset = this.selected - h + 1;
    const most = Math.max(0, this.#rows.length - h);
    if (this.offset > most) this.offset = most;
    if (this.offset < 0) this.offset = 0;

    for (let y = 0; y < h; y++) {
      const i = y + this.offset;
      if (i >= this.#rows.length) break;
      const row = this.#rows[i]!;
      const node = row.node;
      const on = i === this.selected;
      const style = on ? this.highlight : node.style ?? (node.branch ? this.branchStyle : this.style);
      if (on) s.hline(0, y, s.area.w, " ", style);
      let x = 0;
      // The guides, which say which branch a row hangs off without a box.
      for (let d = 0; d < row.trail.length && x < s.area.w; d++) {
        x += s.text(x, y, row.trail[d]! ? this.icons.line : this.icons.space, on ? style : this.guideStyle);
      }
      if (row.depth > 0) {
        x += s.text(x, y, row.last ? this.icons.last : this.icons.branch, on ? style : this.guideStyle);
      }
      if (node.branch) {
        const arrow = node.expanded ? this.icons.arrowOpen : this.icons.arrowClosed;
        if (arrow !== "") x += s.text(x, y, arrow + " ", on ? style : this.guideStyle);
      }
      const icon = node.icon !== ""
        ? node.icon
        : node.branch
          ? (node.expanded ? this.icons.folderOpen : this.icons.folder)
          : this.icons.of(node.label);
      if (icon !== "") {
        x += s.text(x, y, icon + " ", on ? style : node.iconStyle ?? this.iconStyle);
      }
      s.textIn(x, y, s.area.w - x, node.label, style);
    }
  }

  /// How wide the tree wants to be, which is what a caller sizing a sidebar
  /// asks. Walks only what is expanded, so it costs what is on screen.
  width(): number {
    this.#flatten();
    let most = 0;
    for (let i = 0; i < this.#rows.length; i++) {
      const row = this.#rows[i]!;
      const n = row.depth * 3 + 3 + 2 + widthOf(row.node.label);
      if (n > most) most = n;
    }
    return most;
  }
}
