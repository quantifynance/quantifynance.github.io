# Quantifynance canvas, contract `quantifynance.canvas/1`

The canvas is a board in the user's browser that you, their agent, fill with figures, tables,
key figures and text: a report or working board of what you tested. You need no UI code. The
tools below take and return JSON; every call is validated and answers in one sentence or with a
readable error saying what to fix.

The site ships no market data. Load prices with `load_series` (a CSV you fetched under terms
that allow the user's use), run tests with the other tools, then lay out the results here. Write
model results ("this rule returned 6.1 % a year on these prices after this tax"), never personal
recommendations ("you should buy X").

## Tools

| Tool | Does |
|---|---|
| `canvas_help` | This text. |
| `canvas_get {board?}` | The board as JSON (default: the open one). |
| `canvas_set {board, name?}` | Replace a whole board and open it; `name` creates a new one. |
| `canvas_add {block, after?, board?}` | Add one block after the block `after`, else at the end. Returns its id. |
| `canvas_update {id, block, board?}` | Change fields of a block (shallow: a new `figure`, `items` or `rows` replaces the old one whole). |
| `canvas_remove {id, board?}` | Remove a block. |
| `canvas_figure {source, id?, title?, width?, after?}` | Copy one of the app's own figures onto the board (see "App figures"). |
| `canvas_boards {action, name?, to?}` | `list`, `open`, `new`, `rename` (name to `to`), `delete`. |
| `canvas_import {json}` | Import a board exported as JSON. |

When the user follows your view, writing to the canvas shows it to them.

## Board

```json
{ "version": 1, "title": "Trend rule on my ETF", "blocks": [ … ] }
```

At most 200 blocks. Order is the array order. Each block has:

- `kind`: `text`, `metrics`, `figure` or `table`
- `id` (optional): letters, digits, `_`, `-`, at most 40 characters. It is your handle for
  `canvas_update` and `after`. Left out, an id like `figure3` is generated.
- `width` (optional): `full` (default), `half` or `third` of a row. Blocks flow left to right and
  wrap. Phones show every block full width.

## Blocks

**text**: `{"kind": "text", "text": "## What I tested\nSMA 200 on **world**, 2000–2025."}`.
Markdown subset: `#`, `##`, `###` headings, paragraphs (blank line between), `-` or `1.` lists,
`**bold**`, `*italic*`, `` `code` ``, `[link](https://…)`. HTML is shown as text. At most 20,000
characters.

**metrics**: up to 8 key figures in a row.

```json
{ "kind": "metrics", "title": "2000–2025, German tax",
  "items": [ { "label": "Return a year", "value": "6.1%", "note": "buy and hold 5.2%", "tone": "good" },
             { "label": "Max drawdown", "value": "-31%", "tone": "bad" } ] }
```

`value` is a string (shown as is) or a number. `tone` (`good`, `bad`) colours the value.

**table**: `{"kind": "table", "title": "…", "columns": ["Year", "Rule", "B&H"], "rows": [["2008", "-3.1%", "-40.2%"]], "caption": "…"}`.
Cells are strings, numbers or null. Every row has one cell per column. At most 30 columns and
2,000 rows.

**figure**: `{"kind": "figure", "figure": { … }}` with one of three figure types.

## Figures

### chart: layers over two axes

```json
{ "type": "chart", "title": "Value after tax", "caption": "log scale",
  "x": { "type": "time" },
  "y": { "log": true, "format": "money", "label": "EUR" },
  "height": 260,
  "layers": [
    { "mark": "line", "name": "Rule", "color": "c1", "data": [["2020-01-02", 100], ["2020-01-03", 101.4]] },
    { "mark": "band", "name": "P10–P90", "color": "c1", "data": [["2020-01-02", 90, 112]] },
    { "mark": "rule", "y": 100, "label": "start" }
  ] }
```

- **Axes** (`x`, `y`, both optional): `type` is `time` (ISO dates `2024-01-31` or months
  `2024-01`), `linear` (numbers) or `band` (categories in order of first appearance). Left out, it
  follows the data. Also `label`, `format` (`number`, `percent` where 0.05 shows as 5 %, `money`),
  `min`, `max`, and `log` (y only, values above 0).
- **Layers** (1 to 24), drawn in order. Each has a `mark` and `data` rows `[x, y]`; a null y
  leaves a gap.
  - `line`, `area` (filled to 0), `point` (scatter), `bar` (several bar layers stand side by side)
  - `band`: rows `[x, y, y2]`, the range between them (fans, confidence intervals)
  - `rule`: no data; a reference line at `y` (horizontal) or `x` (vertical), with an optional
    `label`
- `name` labels the legend and tooltip. `color` is `c1`–`c6` (the series palette, used in order
  when left out), `muted`, `good` or `bad`. `dash: true` dashes a line.
- At most 20,000 rows per layer. Thin long daily series to a few thousand points.
- `height` in pixels, from 120 to 640 (default 260).

### heatmap

```json
{ "type": "heatmap", "title": "Return by SMA length and band",
  "x": ["100", "150", "200"], "y": ["0%", "2%"],
  "values": [[0.051, 0.058, 0.061], [0.049, 0.060, 0.059]], "format": "percent" }
```

`values` has one row per `y` label with one value per `x` label (null: empty cell). At most 200
by 200.

### image: your own figure

```json
{ "type": "image", "title": "Rolling beta", "alt": "Rolling 1-year beta of the rule, 0.4 to 1.1",
  "src": "data:image/svg+xml;base64,PHN2ZyB4bWxucz0…" }
```

For anything the chart grammar cannot draw: make it yourself (matplotlib, Vega, hand-written
SVG) and pass it as a base64 data URL of SVG, PNG, JPEG or WebP, at most about 2 MB. It is shown
as an image, so scripts inside an SVG never run. `alt` describes it in words.

## App figures

`canvas_figure {source}` copies a figure the app computed. It becomes an ordinary block with
frozen data, so the board stays as it was when the app recomputes, and you can change it with
`canvas_update`:

| source | needs | becomes |
|---|---|---|
| `evaluation.value` | a backtest | chart: the rule and buy and hold over time (and pinned rules) |
| `evaluation.drawdown` | a backtest | chart: drawdowns |
| `evaluation.years` | a backtest | chart: calendar-year returns as bars |
| `evaluation.kpis` | a backtest | metrics: growth, drawdown, value if sold, tax, Sharpe, trades |
| `plan.fan` | `run_plan` | chart: the plan's median with P25–P75 and P10–P90 bands |
| `search.front` | `optimise` | chart: the search's trade-offs (drawdown against the goal) |
| `data.prices` | loaded prices | chart: up to 6 assets indexed to 100 |

To get the numbers behind them, use `get_state` (evaluation, search) or the tools' own answers,
and draw your own chart from them.

## A short session

```
load_series {csv, name}                      → prices loaded
set_strategy {…} / backtest {}               → evaluation
canvas_boards {action: "new", name: "SMA 200 check"}
canvas_add {block: {kind: "text", id: "intro", text: "## Question\nDoes SMA 200 on world beat holding after tax?"}}
canvas_figure {source: "evaluation.kpis", id: "kpis"}
canvas_figure {source: "evaluation.value", id: "value", width: "half"}
canvas_figure {source: "evaluation.drawdown", id: "dd", width: "half"}
canvas_add {block: {kind: "text", id: "verdict", text: "## What it shows\n…"}}
note {text: "I put my findings on the canvas board 'SMA 200 check'."}
```

## Versions

`version` is 1. Within version 1, fields are only added, never removed or changed in meaning. A
breaking change would make version 2, and boards of version 1 keep working.
