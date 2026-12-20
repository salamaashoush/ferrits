// A todo list, in three parts, over raygui.
//
// Model, view, controller, kept genuinely apart: the model knows nothing about
// drawing, the view returns what the user did rather than acting on it, and the
// controller is the only thing that changes anything. That separation is the
// point of the example -- an immediate-mode UI redraws everything every frame,
// which is usually where the discipline goes, and it does not have to.
//
//     ferrits run examples/raylib/todo.ts

import { window, draw, frame, gui, TextBuffer, input, Key, mouse } from "@ferrits/raylib";
import { Rectangle, Vector2 } from "@ferrits/math/linear";
import { Color, RAYWHITE, DARKGRAY, LIGHTGRAY, GRAY, RED, GREEN, SKYBLUE, WHITE, BLACK } from "@ferrits/math/colors";

// ------------------------------------------------------------------- model

class Todo {
  id: number;
  title: string;
  done: boolean;
  constructor(id: number, title: string) {
    this.id = id;
    this.title = title;
    this.done = false;
  }
}

type Filter = "all" | "active" | "done";

class TodoList {
  private items: Todo[] = [];
  private nextId = 1;
  filter: Filter = "all";

  add(title: string): void {
    const t = title.trim();
    if (t.length === 0) return;
    this.items.push(new Todo(this.nextId, t));
    this.nextId++;
  }

  toggle(id: number): void {
    for (const t of this.items) if (t.id === id) t.done = !t.done;
  }

  remove(id: number): void {
    this.items = this.items.filter((t) => t.id !== id);
  }

  clearDone(): void {
    this.items = this.items.filter((t) => !t.done);
  }

  get all(): Todo[] { return this.items; }
  get visible(): Todo[] {
    if (this.filter === "active") return this.items.filter((t) => !t.done);
    if (this.filter === "done") return this.items.filter((t) => t.done);
    return this.items;
  }
  get remaining(): number { return this.items.filter((t) => !t.done).length; }
  get total(): number { return this.items.length; }
}

// -------------------------------------------------------------------- view

/// What the user did this frame. The view decides nothing; it reports.
interface Action {
  add: boolean;
  toggle: number;
  remove: number;
  filter: Filter;
  clearDone: boolean;
  editing: boolean;
}

const PAD = 14;
const ROW = 34;
const FIELD = new TextBuffer(96);

function view(model: TodoList, editing: boolean, scroll: number): Action {
  const w = window.width;
  const act: Action = {
    add: false, toggle: -1, remove: -1,
    filter: model.filter, clearDone: false, editing,
  };

  draw.clear(RAYWHITE);

  // Title bar.
  draw.rect(new Rectangle(0, 0, w, 56), SKYBLUE);
  draw.text("todo", new Vector2(PAD, 16), { size: 26, color: WHITE });
  draw.text(`${model.remaining} of ${model.total} left`,
            new Vector2(w - 170, 22), { size: 16, color: WHITE });

  // The new-item row.
  const fieldRect = new Rectangle(PAD, 70, w - PAD * 2 - 90, ROW);
  const r = gui.textBox(fieldRect, FIELD, editing);
  if (r.toggled) act.editing = !editing;
  if (gui.button(new Rectangle(w - PAD - 80, 70, 80, ROW), "Add")) act.add = true;
  // Enter commits too, which is what anybody typing into a field expects.
  if (editing && input.pressed(Key.Enter)) act.add = true;

  // The filter tabs.
  const tabs = new Rectangle(PAD, 70 + ROW + 8, 210, 26);
  const which = gui.toggleGroup(tabs, "All;Active;Done",
                                model.filter === "all" ? 0 : model.filter === "active" ? 1 : 2);
  act.filter = which === 1 ? "active" : which === 2 ? "done" : "all";

  if (model.all.some((t) => t.done)) {
    if (gui.button(new Rectangle(w - PAD - 110, 70 + ROW + 8, 110, 26), "Clear done")) {
      act.clearDone = true;
    }
  }

  // The list.
  const top = 70 + ROW + 8 + 26 + 10;
  const items = model.visible;
  if (items.length === 0) {
    draw.textCentred("nothing here", new Vector2(w / 2, top + 60),
                     { size: 18, color: LIGHTGRAY });
    return act;
  }

  let y = top - scroll;
  for (const t of items) {
    const row = new Rectangle(PAD, y, w - PAD * 2, ROW);
    if (y + ROW > top && y < window.height) {
      const hovered = draw.hits.rect(mouse.position, row);
      if (hovered) draw.rect(row, new Color(0, 0, 0, 12), { rounded: 0.25 });

      const box = new Rectangle(row.x + 6, row.y + 8, 18, 18);
      if (gui.checkBox(box, "", t.done) !== t.done) act.toggle = t.id;

      draw.text(t.title, new Vector2(row.x + 34, row.y + 9),
                { size: 18, color: t.done ? LIGHTGRAY : DARKGRAY });
      if (t.done) {
        const width = draw.measure(t.title, { size: 18 }).x;
        draw.line(new Vector2(row.x + 34, row.y + 18),
                  new Vector2(row.x + 34 + width, row.y + 18), LIGHTGRAY, 2);
      }
      if (hovered && gui.button(new Rectangle(row.right - 28, row.y + 6, 22, 22), "x")) {
        act.remove = t.id;
      }
    }
    y += ROW + 4;
  }

  return act;
}

// -------------------------------------------------------------- controller

const model = new TodoList();
model.add("read the marshalling notes in genshim.py");
model.add("draw a triangle");
model.add("ship it");
model.toggle(2);

let editing = false;
let scroll = 0;

window.open(560, 520, "todo", { resizable: true });

await frame(() => {
  const act = view(model, editing, scroll);

  editing = act.editing;
  model.filter = act.filter;
  if (act.add) {
    model.add(FIELD.text);
    FIELD.clear();
  }
  if (act.toggle >= 0) model.toggle(act.toggle);
  if (act.remove >= 0) model.remove(act.remove);
  if (act.clearDone) model.clearDone();

  // Scrolling, clamped to what there is.
  const listHeight = model.visible.length * (ROW + 4);
  const viewHeight = window.height - 150;
  const maxScroll = Math.max(0, listHeight - viewHeight);
  scroll = Math.min(maxScroll, Math.max(0, scroll - mouse.wheel * 30));

  if (window.shouldClose) window.close();
});

console.log(`${model.remaining} left of ${model.total}`);
