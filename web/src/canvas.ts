// The canvas: boards of text, key figures, tables and figures that the user's agent (or the user)
// lays out. The contract (quantifynance.canvas/1) is documented for agents in public/canvas.md (served at /canvas.md).
import { z } from "zod";
import { createStore } from "zustand/vanilla";

export const CANVAS_VERSION = 1;

const name = z.string().min(1).max(120);
const id = z
  .string()
  .regex(/^[A-Za-z0-9_-]{1,40}$/, "letters, digits, _ or -, at most 40")
  .describe("your handle for the block; generated when left out");
const width = z.enum(["full", "half", "third"]).describe("share of the row; default full");
const color = z.enum(["c1", "c2", "c3", "c4", "c5", "c6", "muted", "good", "bad"]).describe("palette colour; default by layer order");
const format = z.enum(["number", "percent", "money"]).describe("percent: 0.05 shows as 5%");
const x = z.union([z.string().max(40), z.number()]);
const y = z.number().nullable();

const axis = z.strictObject({
  type: z.enum(["time", "linear", "band"]).optional().describe("time: ISO dates; linear: numbers; band: categories. Default: from the data"),
  label: z.string().max(80).optional(),
  log: z.boolean().optional().describe("log scale (y only, positive values)"),
  format: format.optional(),
  min: z.number().optional(),
  max: z.number().optional(),
});

const layer = z.strictObject({
  mark: z.enum(["line", "area", "point", "bar", "band", "rule"]).describe("band: the range between y and y2; rule: a reference line at `y` (horizontal) or `x` (vertical)"),
  name: z.string().max(60).optional().describe("legend and tooltip label"),
  color: color.optional(),
  dash: z.boolean().optional(),
  data: z
    .array(z.union([z.tuple([x, y]), z.tuple([x, y, y])]))
    .max(20_000)
    .optional()
    .describe("rows [x, y] or [x, y, y2]; null y leaves a gap"),
  y: z.number().optional().describe("rule only"),
  x: x.optional().describe("rule only"),
  label: z.string().max(60).optional().describe("rule only: text at the line"),
});

const caption = z.string().max(400).optional();

const chart = z.strictObject({
  type: z.literal("chart"),
  title: z.string().max(120).optional(),
  caption,
  x: axis.optional(),
  y: axis.optional(),
  height: z.number().min(120).max(640).optional().describe("pixels; default 260"),
  layers: z.array(layer).min(1).max(24),
});

const heatmap = z.strictObject({
  type: z.literal("heatmap"),
  title: z.string().max(120).optional(),
  caption,
  x: z.array(z.string().max(40)).min(1).max(200).describe("column labels"),
  y: z.array(z.string().max(40)).min(1).max(200).describe("row labels"),
  values: z.array(z.array(z.number().nullable())).describe("one row per y label, one value per x label"),
  format: format.optional(),
});

const image = z.strictObject({
  type: z.literal("image"),
  title: z.string().max(120).optional(),
  caption,
  src: z
    .string()
    .max(2_800_000)
    .regex(/^data:image\/(svg\+xml|png|jpeg|webp);base64,[A-Za-z0-9+/=]+$/, "a base64 data URL of an SVG, PNG, JPEG or WebP image")
    .describe("a figure you made yourself, as a data URL; shown as an image, so scripts never run"),
  alt: z.string().min(1).max(400),
});

export const figureSchema = z.discriminatedUnion("type", [chart, heatmap, image]);

const cell = z.union([z.string().max(400), z.number(), z.null()]);

export const blockSchema = z.discriminatedUnion("kind", [
  z.strictObject({ kind: z.literal("text"), id: id.optional(), width: width.optional(), text: z.string().max(20_000).describe("Markdown: # headings, **bold**, *italic*, `code`, lists, [links](https://…); no HTML") }),
  z.strictObject({
    kind: z.literal("metrics"),
    id: id.optional(),
    width: width.optional(),
    title: z.string().max(120).optional(),
    items: z
      .array(z.strictObject({ label: z.string().min(1).max(60), value: z.union([z.string().max(40), z.number()]), note: z.string().max(120).optional(), tone: z.enum(["good", "bad"]).optional() }))
      .min(1)
      .max(8),
  }),
  z.strictObject({ kind: z.literal("figure"), id: id.optional(), width: width.optional(), figure: figureSchema }),
  z.strictObject({
    kind: z.literal("table"),
    id: id.optional(),
    width: width.optional(),
    title: z.string().max(120).optional(),
    caption,
    columns: z.array(z.string().max(60)).min(1).max(30),
    rows: z.array(z.array(cell)).max(2000),
  }),
]);

export const boardSchema = z.strictObject({
  version: z.literal(CANVAS_VERSION),
  title: name,
  blocks: z.array(blockSchema).max(200),
});

export type Figure = z.infer<typeof figureSchema>;
export type Chart = z.infer<typeof chart>;
export type Heatmap = z.infer<typeof heatmap>;
export type Layer = z.infer<typeof layer>;
export type BlockInput = z.infer<typeof blockSchema>;
export type Block = BlockInput & { id: string };
export type Board = { version: 1; title: string; blocks: Block[] };

/** Checks what zod cannot: rows fit their mark, heatmap shape, unique ids. Throws a readable error. */
export function checkBlock(b: BlockInput) {
  if (b.kind === "table" && b.rows.some((r) => r.length !== b.columns.length)) throw new Error(`Table ${b.id ?? ""}: every row needs ${b.columns.length} cells, one per column.`);
  if (b.kind !== "figure") return;
  const f = b.figure;
  if (f.type === "heatmap") {
    if (f.values.length !== f.y.length || f.values.some((r) => r.length !== f.x.length)) throw new Error(`Heatmap: values needs ${f.y.length} rows of ${f.x.length} values (one row per y label).`);
    return;
  }
  if (f.type !== "chart") return;
  f.layers.forEach((l, k) => {
    const what = `Layer ${k + 1} (${l.mark}${l.name ? ` ${l.name}` : ""})`;
    if (l.mark === "rule") {
      if (l.y === undefined && l.x === undefined) throw new Error(`${what}: a rule needs y or x.`);
      return;
    }
    if (!l.data?.length) throw new Error(`${what}: needs data rows [x, y].`);
    if (l.mark === "band" && l.data.some((r) => r.length < 3)) throw new Error(`${what}: a band needs rows [x, y, y2].`);
    if (f.x?.type === "time" && l.data.some((r) => typeof r[0] !== "string" || !/^\d{4}-\d{2}(-\d{2})?$/.test(r[0]))) throw new Error(`${what}: a time axis needs ISO dates ("2024-01-31") as x.`);
    if (f.x?.type === "linear" && l.data.some((r) => typeof r[0] !== "number")) throw new Error(`${what}: a linear axis needs numbers as x.`);
  });
  if (f.y?.log && f.layers.some((l) => l.data?.some((r) => (r[1] !== null && r[1] <= 0) || (r[2] !== undefined && r[2] !== null && r[2] <= 0)))) throw new Error("A log axis needs values above 0.");
}

export type CanvasState = { boards: Record<string, Board>; current: string };

const KEY = "quantifynance.canvas";
const empty = (title: string): Board => ({ version: 1, title, blocks: [] });
const FIRST: CanvasState = { boards: { Board: empty("Board") }, current: "Board" };

function stored(): CanvasState {
  try {
    const s = JSON.parse(localStorage.getItem(KEY) ?? "null") as CanvasState | null;
    if (!s || !s.boards || !s.boards[s.current]) return FIRST;
    // A board that no longer parses is dropped, not shown half.
    const boards = Object.fromEntries(Object.entries(s.boards).filter(([, b]) => boardSchema.safeParse(b).success));
    return boards[s.current] ? { boards, current: s.current } : FIRST;
  } catch {
    return FIRST;
  }
}

export const canvasStore = createStore<CanvasState>(() => stored());
canvasStore.subscribe((s) => {
  try {
    localStorage.setItem(KEY, JSON.stringify(s));
  } catch {
    /* private window or full: the boards live until the tab closes; export to keep them */
  }
});

const state = () => canvasStore.getState();

export function board(nameOrCurrent?: string): Board {
  const n = nameOrCurrent ?? state().current;
  const b = state().boards[n];
  if (!b) throw new Error(`No board "${n}". Boards: ${Object.keys(state().boards).join(", ")}.`);
  return b;
}

function put(n: string, b: Board) {
  canvasStore.setState((s) => ({ boards: { ...s.boards, [n]: b } }));
}

function freshId(b: Board, kind: string): string {
  const used = new Set(b.blocks.map((x) => x.id));
  for (let i = 1; ; i++) if (!used.has(`${kind}${i}`)) return `${kind}${i}`;
}

function withIds(blocks: BlockInput[]): Block[] {
  const out: Block[] = [];
  for (const b of blocks) {
    checkBlock(b);
    const tmp: Board = { version: 1, title: "", blocks: out };
    if (b.id && out.some((x) => x.id === b.id)) throw new Error(`Two blocks have the id "${b.id}".`);
    out.push({ ...b, id: b.id ?? freshId(tmp, b.kind) } as Block);
  }
  return out;
}

/** Replaces a whole board (creates it when new) and opens it. */
export function setBoard(input: z.infer<typeof boardSchema>, as?: string): string {
  const n = as ?? state().current;
  put(n, { version: 1, title: input.title, blocks: withIds(input.blocks) });
  canvasStore.setState({ current: n });
  return `Board "${n}" has ${input.blocks.length} blocks`;
}

/** Adds a block after `after` (an id), else at the end; returns its id. */
export function addBlock(input: BlockInput, after?: string, on?: string): string {
  const n = on ?? state().current;
  const b = board(n);
  checkBlock(input);
  if (input.id && b.blocks.some((x) => x.id === input.id)) throw new Error(`The board already has a block "${input.id}": canvas_update changes it.`);
  if (b.blocks.length >= 200) throw new Error("A board holds at most 200 blocks.");
  const block = { ...input, id: input.id ?? freshId(b, input.kind) } as Block;
  const at = after === undefined ? b.blocks.length : b.blocks.findIndex((x) => x.id === after) + 1;
  if (after !== undefined && at === 0) throw new Error(`No block "${after}" on board "${n}".`);
  put(n, { ...b, blocks: [...b.blocks.slice(0, at), block, ...b.blocks.slice(at)] });
  return block.id;
}

/** Changes a block's fields (shallow: a new `figure` or `items` replaces the old one whole). */
export function updateBlock(blockId: string, patch: Record<string, unknown>, on?: string) {
  const n = on ?? state().current;
  const b = board(n);
  const i = b.blocks.findIndex((x) => x.id === blockId);
  if (i < 0) throw new Error(`No block "${blockId}" on board "${n}".`);
  const next = blockSchema.safeParse({ ...b.blocks[i], ...patch, id: blockId });
  if (!next.success) throw new Error(next.error.issues.map((e) => `${e.path.join(".") || "block"}: ${e.message}`).join("; "));
  checkBlock(next.data);
  put(n, { ...b, blocks: b.blocks.map((x, k) => (k === i ? ({ ...next.data, id: blockId } as Block) : x)) });
}

export function removeBlock(blockId: string, on?: string) {
  const n = on ?? state().current;
  const b = board(n);
  if (!b.blocks.some((x) => x.id === blockId)) throw new Error(`No block "${blockId}" on board "${n}".`);
  put(n, { ...b, blocks: b.blocks.filter((x) => x.id !== blockId) });
}

export function moveBlock(blockId: string, by: -1 | 1) {
  const b = board();
  const i = b.blocks.findIndex((x) => x.id === blockId);
  const j = i + by;
  if (i < 0 || j < 0 || j >= b.blocks.length) return;
  const blocks = [...b.blocks];
  [blocks[i], blocks[j]] = [blocks[j], blocks[i]];
  put(state().current, { ...b, blocks });
}

export function openBoard(n: string) {
  board(n);
  canvasStore.setState({ current: n });
}

export function newBoard(n: string) {
  if (state().boards[n]) throw new Error(`A board "${n}" exists already.`);
  put(n, empty(n));
  canvasStore.setState({ current: n });
}

export function renameBoard(from: string, to: string) {
  const b = board(from);
  if (from === to) return;
  if (state().boards[to]) throw new Error(`A board "${to}" exists already.`);
  canvasStore.setState((s) => {
    const { [from]: _, ...rest } = s.boards;
    return { boards: { ...rest, [to]: { ...b, title: b.title === from ? to : b.title } }, current: s.current === from ? to : s.current };
  });
}

export function deleteBoard(n: string) {
  board(n);
  canvasStore.setState((s) => {
    const { [n]: _, ...rest } = s.boards;
    const boards = Object.keys(rest).length ? rest : { Board: empty("Board") };
    return { boards, current: s.current === n ? Object.keys(boards)[0] : s.current };
  });
}

/** A board read from an exported file: validated like an agent's. */
export function importBoard(text: string): string {
  let raw: unknown;
  try {
    raw = JSON.parse(text);
  } catch {
    throw new Error("The file is not JSON.");
  }
  const parsed = boardSchema.safeParse(raw);
  if (!parsed.success) throw new Error(`Not a canvas board (quantifynance.canvas/1): ${parsed.error.issues.slice(0, 3).map((e) => `${e.path.join(".")}: ${e.message}`).join("; ")}`);
  let n = parsed.data.title;
  for (let k = 2; state().boards[n]; k++) n = `${parsed.data.title} (${k})`;
  return setBoard(parsed.data, n);
}

/** One line per block, for get_state and see_page. */
export function outline(b: Board): string[] {
  return b.blocks.map((x) => {
    const what =
      x.kind === "text"
        ? (x.text.split("\n")[0] ?? "").slice(0, 60)
        : x.kind === "figure"
          ? `${x.figure.type}${x.figure.title ? `: ${x.figure.title}` : ""}`
          : x.kind === "table"
            ? `${x.rows.length} rows${x.title ? `: ${x.title}` : ""}`
            : `${x.items.length} figures${x.title ? `: ${x.title}` : ""}`;
    return `${x.id} (${x.kind}, ${x.width ?? "full"}) ${what}`;
  });
}

/** Markdown subset to a tree the view renders (no HTML is ever produced from the text). */
export type Inline = { t: "text" | "b" | "i" | "code"; v: string } | { t: "a"; v: string; href: string };
export type MdBlock = { t: "h"; level: 1 | 2 | 3; v: Inline[] } | { t: "p"; v: Inline[] } | { t: "ul" | "ol"; items: Inline[][] };

export function inline(s: string): Inline[] {
  const out: Inline[] = [];
  const re = /\*\*([^*]+)\*\*|\*([^*]+)\*|`([^`]+)`|\[([^\]]+)\]\((https?:\/\/[^\s)]+)\)/g;
  let last = 0;
  for (let m = re.exec(s); m; m = re.exec(s)) {
    if (m.index > last) out.push({ t: "text", v: s.slice(last, m.index) });
    if (m[1] !== undefined) out.push({ t: "b", v: m[1] });
    else if (m[2] !== undefined) out.push({ t: "i", v: m[2] });
    else if (m[3] !== undefined) out.push({ t: "code", v: m[3] });
    else out.push({ t: "a", v: m[4], href: m[5] });
    last = m.index + m[0].length;
  }
  if (last < s.length) out.push({ t: "text", v: s.slice(last) });
  return out;
}

export function markdown(text: string): MdBlock[] {
  const out: MdBlock[] = [];
  let para: string[] = [];
  const flush = () => {
    if (para.length) out.push({ t: "p", v: inline(para.join(" ")) });
    para = [];
  };
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    const h = /^(#{1,3})\s+(.*)$/.exec(line);
    const ul = /^[-*]\s+(.*)$/.exec(line);
    const ol = /^\d+[.)]\s+(.*)$/.exec(line);
    if (!line) flush();
    else if (h) {
      flush();
      out.push({ t: "h", level: h[1].length as 1 | 2 | 3, v: inline(h[2]) });
    } else if (ul || ol) {
      flush();
      const t = ul ? "ul" : "ol";
      const prev = out.at(-1);
      const item = inline((ul ?? ol)![1]);
      if (prev && prev.t === t) prev.items.push(item);
      else out.push({ t, items: [item] });
    } else para.push(line);
  }
  flush();
  return out;
}
