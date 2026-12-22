// Corral for Fresh: run R code from the editor in the shared console (pane corral:r).
//
//   Ctrl+R (or Ctrl+Enter)    selection, or the whole statement under the cursor
//                             (multi-line pipes and ggplot chains included), then
//                             move to the next statement
//   F5 (or Ctrl+Shift+Enter)  the whole file, with source(echo = TRUE)
//   F6 (or Ctrl+Alt+C)        in a .qmd or .Rmd, the chunk under the cursor
//   F7 (or Ctrl+Alt+P)        in a .qmd or .Rmd, the chunks above it
//   Ctrl+L (or Alt+-)         " <- "
//   Ctrl+U (or Ctrl+Shift+M)  " |> "
//   Ctrl+S                    save; in the temporary scratch file, ask for a name in the project
//
// Messages and the palette's names follow Corral's language (English or Spanish).
//
// Code from a .py file goes to the Python console and code from a .R file to
// the R console; corral brings the right one into view (and starts Python the
// first time). Other files go to whichever console is showing. In a Quarto or R
// Markdown document each chunk goes to the console of its language ({r}, {python}, {sql}).
//
// Through Warp and herdr, Ctrl+Enter arrives as plain Enter and Alt chords get
// split, so the first key of each pair is the one that works there.
// Keys are bound in ~/.config/fresh/config.json (see corral-term/fresh/config.json).

const editor = getEditor();

// Corral's language: CORRAL_LANG (Corral sets it when it opens the editor), else
// `language` in ~/.config/corral/config.json (`corral config language`), else English.
let langCache: [number, string] = [-Infinity, "en"];
const corralConfigDir = (editor.getEnv("XDG_CONFIG_HOME") || (editor.getEnv("HOME") || "") + "/.config") + "/corral";

// One of Corral's settings (`corral config`), or null when it isn't set or can't be read.
function setting(key: string): unknown {
  try {
    const text = editor.readFile(corralConfigDir + "/config.json");
    return text ? JSON.parse(text)[key] ?? null : null;
  } catch (e) {
    return null;
  }
}

function normalizeLang(value: unknown): string | null {
  const v = String(value || "").trim().toLowerCase();
  if (["en", "english", "inglés", "ingles"].includes(v)) return "en";
  if (["es", "spanish", "español", "espanol"].includes(v)) return "es";
  return null;
}

function lang(): string {
  const now = Date.now();
  if (now - langCache[0] < 2000) return langCache[1];
  const value = normalizeLang(editor.getEnv("CORRAL_LANG")) || normalizeLang(setting("language"));
  langCache = [now, value || "en"];
  return langCache[1];
}

// The text in the user's language.
function tr(en: string, es: string): string {
  return lang() === "es" ? es : en;
}

// Corral scratch files: <project>/.corral/<name>/draft.R (borrador.R in Spanish),
// or draft.py when the layout starts with Python, or the temp folder.
const SCRATCH_NAME = /^(draft|borrador)\.(R|py)$/;

function isScratch(path: string): boolean {
  return /\/(\.corral|corral\/drafts)\/[^/]+\/(draft|borrador)\.(R|py)$/.test(path || "");
}

// Any file inside a scratch folder (git-ignored, removed after two days).
function inScratchFolder(path: string): boolean {
  return /\/(\.corral|corral\/drafts)\/[^/]+\/[^/]+$/.test(path || "");
}

// The project a scratch file belongs to: the folder holding .corral/, else Fresh's folder.
function projectOf(path: string): string {
  const i = (path || "").indexOf("/.corral/");
  return i > 0 ? path.slice(0, i) : editor.getCwd();
}
const MAX_LINES = 400;

// Code without strings and comments, enough to count brackets and see how a line ends.
function codeOnly(line: string): string {
  let out = "";
  let quote: string | null = null;
  for (let i = 0; i < line.length; i++) {
    const c = line[i];
    if (quote) {
      if (c === "\\") { i++; continue; }
      if (c === quote) quote = null;
      continue;
    }
    if (c === '"' || c === "'" || c === "`") { quote = c; out += " "; continue; }
    if (c === "#") break;
    out += c;
  }
  return out;
}

function depthChange(code: string): number {
  let d = 0;
  for (const c of code) {
    if (c === "(" || c === "[" || c === "{") d++;
    else if (c === ")" || c === "]" || c === "}") d--;
  }
  return d;
}

// A line ending like this continues on the next one.
const CONTINUES = /(\+|-|\*|\/|\^|&|\||,|~|=|<-|\|>|%[^%\s]*%|\(|\[|\{)\s*$/;
// A line starting like this continues the previous one.
const CONTINUATION = /^\s*(\)|\]|\}|\|>|%[^%\s]*%|\+|&|\||,)/;

function isBlank(line: string): boolean {
  return codeOnly(line).trim() === "";
}

// [first, last] lines of the top-level statement that contains `line`.
function statementAt(lines: string[], line: number): [number, number] {
  const depth: number[] = [0];
  for (let i = 0; i < lines.length; i++) depth.push(depth[i] + depthChange(codeOnly(lines[i])));

  let first = line;
  while (first > 0 && line - first < MAX_LINES) {
    const prev = codeOnly(lines[first - 1]);
    const inside = depth[first] > 0;
    if (inside || CONTINUES.test(prev) || CONTINUATION.test(codeOnly(lines[first]))) first--;
    else break;
  }
  let last = line;
  while (last < lines.length - 1 && last - first < MAX_LINES) {
    const insideAfter = depth[last + 1] > depth[first];
    const next = lines[last + 1];
    if (insideAfter || CONTINUES.test(codeOnly(lines[last])) || CONTINUATION.test(codeOnly(next))) last++;
    else break;
  }
  return [first, last];
}

// Indentation after Enter, the way Air writes R: one level inside an open
// bracket (counted from the line that opened it), one level for the lines that
// continue a pipe or operator chain, and back to the start of the statement
// once it is complete. Fresh's own rules can't express the last two.
const OPERATOR_END = /(\|>|%[^%\s]*%|\+|-|\*|\/|\^|&|\||~|=)\s*$/;
const INDENT_UNIT = 2;

function leading(line: string): number {
  return line.length - line.replace(/^[ \t]+/, "").length;
}

// Columns for the line after `p` (the last non-blank line before the cursor).
function indentAfter(lines: string[], p: number): number {
  const [first] = statementAt(lines.slice(0, p + 1), p);
  const open: number[] = [];
  for (let i = first; i <= p; i++) {
    for (const c of codeOnly(lines[i])) {
      if (c === "(" || c === "[" || c === "{") open.push(leading(lines[i]));
      else if ((c === ")" || c === "]" || c === "}") && open.length) open.pop();
    }
  }
  const continues = OPERATOR_END.test(codeOnly(lines[p]));
  const base = open.length ? open[open.length - 1] + INDENT_UNIT : leading(lines[first]);
  return base + (continues ? INDENT_UNIT : 0);
}

let fixingIndent = false;
registerHandler("corral_indent", async function (args: { buffer_id: number; text: string }) {
  if (fixingIndent) return;
  try {
    // Only a plain Enter: a newline plus the indentation Fresh chose.
    if (!/^\r?\n[ \t]*$/.test(args.text || "")) return;
    const id = args.buffer_id;
    if (id !== editor.getActiveBufferId()) return;
    if (!/\.[Rr]$/.test(editor.getBufferPath(id) || "")) return;
    const cursor = editor.getCursorPosition();
    const lines = (await editor.getBufferText(id, 0, cursor)).split("\n");
    const current = lines[lines.length - 1];
    if (!/^[ \t]*$/.test(current)) return;
    let p = lines.length - 2;
    while (p >= 0 && isBlank(lines[p])) p--;
    if (p < 0) return;
    const want = " ".repeat(indentAfter(lines, p));
    if (want === current) return;
    fixingIndent = true;
    const start = cursor - current.length;
    if (await editor.replaceRange(id, start, cursor, want)) editor.setBufferCursor(id, start + want.length);
  } catch (e) {
    // Leave Fresh's indentation as it is.
  } finally {
    fixingIndent = false;
  }
});
editor.on("after_insert", "corral_indent");

// Which console a file's code goes to; null means the one showing.
function langOf(path: string): string | null {
  if (/\.py$/i.test(path)) return "python";
  if (/\.sql$/i.test(path)) return "sql";
  if (/\.(R|r|Rprofile)$/.test(path)) return "r";
  return null;
}

function langArgs(buf: number): string[] {
  const lang = langOf(editor.getBufferPath(buf) || "");
  return lang ? ["--lang", lang] : [];
}

// SQL: the lines where a statement ends, at a ; outside strings, quoted names and
// comments (a string can span lines).
function sqlEnds(lines: string[]): number[] {
  const ends: number[] = [];
  let quote: string | null = null;
  let block = false;
  for (let n = 0; n < lines.length; n++) {
    const l = lines[n];
    let ended = false;
    for (let i = 0; i < l.length; i++) {
      const c = l[i];
      if (block) {
        if (c === "*" && l[i + 1] === "/") { block = false; i++; }
        continue;
      }
      if (quote) {
        if (c === quote) quote = null;
        continue;
      }
      if (c === "'" || c === '"') { quote = c; continue; }
      if (c === "-" && l[i + 1] === "-") break;
      if (c === "/" && l[i + 1] === "*") { block = true; i++; continue; }
      if (c === ";") ended = true;
    }
    if (ended) ends.push(n);
  }
  return ends;
}

// [first, last] lines of the SQL statement at `line`: from the line after the
// previous ; to the line with its own, comments above it included (-- name: x).
function sqlStatementAt(lines: string[], line: number): [number, number] {
  const ends = sqlEnds(lines);
  const before = ends.filter((e) => e < line);
  let first = before.length ? before[before.length - 1] + 1 : 0;
  const after = ends.find((e) => e >= line);
  let last = after === undefined ? lines.length - 1 : after;
  while (first < last && lines[first].trim() === "") first++;
  while (last > first && lines[last].trim() === "") last--;
  return [first, last];
}

// The connection a .sql file runs on: `-- connection: con` among the comments at its top
// names a DBI connection of the R session, as {sql connection=con} does in a document.
// "" without that line, and null when the file has another one further down: which
// database a statement goes to must not be a guess.
function sqlConnection(text: string): string | null {
  const piece = /\s+|--(.*)|\/\*[\s\S]*?\*\//y;
  let con = "";
  let at = 0;
  for (let m = piece.exec(text); m && !con; m = piece.exec(text)) {
    con = /^\s*connection:\s*(\S.*?)\s*$/.exec(m[1] ?? "")?.[1] ?? "";
    at = piece.lastIndex;
  }
  // The rest without its strings, quoted names and block comments, where such a line is only text.
  const rest = text.slice(at).replace(/--.*|\/\*[\s\S]*?\*\/|'[^']*'|"[^"]*"/g, (m) => (m.startsWith("--") ? m : " "));
  return /^\s*--\s*connection:[ \t]*\S/m.test(rest) ? null : con;
}

// Where a file's code goes, as `corral send` takes it: the console of its language, and
// for SQL the connection the file names. Null (with the reason in the status bar) when
// the file names it in the wrong place.
async function sendArgs(buf: number): Promise<string[] | null> {
  const lang = langArgs(buf);
  if (lang[1] !== "sql") return lang;
  const con = sqlConnection(await editor.getBufferText(buf));
  if (con === null) {
    editor.setStatus(tr("Corral: one -- connection: line, above the first statement",
                        "Corral: una sola línea -- connection:, antes de la primera sentencia"));
    return null;
  }
  return con ? [...lang, "--connection", con] : lang;
}

// Python: brackets and triple-quoted strings carried from one line to the next.
function pyScan(raw: string, state: { depth: number; triple: string | null }): void {
  let i = 0;
  while (i < raw.length) {
    if (state.triple) {
      const end = raw.indexOf(state.triple, i);
      if (end < 0) return;
      i = end + 3;
      state.triple = null;
      continue;
    }
    const c = raw[i];
    if (c === "#") return;
    if (raw.startsWith('"""', i) || raw.startsWith("'''", i)) {
      state.triple = raw.substr(i, 3);
      i += 3;
      continue;
    }
    if (c === '"' || c === "'") {
      let j = i + 1;
      while (j < raw.length && raw[j] !== c) j += raw[j] === "\\" ? 2 : 1;
      i = j + 1;
      continue;
    }
    if (c === "(" || c === "[" || c === "{") state.depth++;
    else if (c === ")" || c === "]" || c === "}") state.depth = Math.max(0, state.depth - 1);
    i++;
  }
}

// [first, last] lines of the top-level Python statement that contains `line`:
// a def, class, loop or with block with everything indented under it, a call
// spread over several lines, a decorated function, an if with its elif/else.
function pyStatementAt(lines: string[], line: number): [number, number] {
  const starts: boolean[] = [];
  const state = { depth: 0, triple: null as string | null };
  let continued = false;
  let decorated = false;
  for (let i = 0; i < lines.length; i++) {
    const raw = lines[i];
    const blank = raw.trim() === "" || raw.trim().startsWith("#");
    starts.push(!state.triple && state.depth === 0 && !continued && !decorated && !blank &&
      !/^\s/.test(raw) && !/^[)\]}]/.test(raw) && !/^(else|elif|except|finally)\b/.test(raw));
    pyScan(raw, state);
    if (!blank) {
      continued = !state.triple && /\\\s*$/.test(raw);
      decorated = /^@/.test(raw);
    }
  }
  let first = line;
  while (first > 0 && !starts[first]) first--;
  let next = line + 1;
  while (next < lines.length && !starts[next]) next++;
  let last = next - 1;
  while (last > line && (lines[last].trim() === "" || /^#/.test(lines[last]))) last--;
  return [first, last];
}

// A selection from inside a block, without its common indentation.
function dedent(text: string): string {
  const lines = text.split("\n");
  const widths = lines.filter((l) => l.trim()).map((l) => l.length - l.replace(/^[ \t]+/, "").length);
  const cut = widths.length ? Math.min(...widths) : 0;
  return cut ? lines.map((l) => l.slice(Math.min(cut, l.length - l.replace(/^[ \t]+/, "").length))).join("\n") : text;
}

// ---- R Markdown and Quarto documents

// A .qmd or .Rmd document: its code is in chunks (```{r}, ```{python}, ```{sql}), each
// run in the console of its language, in the same session; the text around them isn't code.
function isDocument(path: string): boolean {
  return /\.(qmd|Rmd|rmd)$/.test(path);
}

// The console a chunk's engine runs in; other engines ({bash}, {ojs}) don't run here.
const CHUNK_LANG: Record<string, string> = { r: "r", python: "python", sql: "sql" };

// A chunk: its engine, its header line, the indentation before its fence, the line of
// that fence, its code (first..last, none when last < first) and its closing line (its
// last line when the next chunk opens without one, lines.length at the end).
type Chunk = { engine: string; header: string; indent: string; open: number; first: number; last: number; close: number };

// A chunk is what knitr runs, by its own patterns for Markdown (knitr::all_patterns$md)
// and its rules (knitr:::group_indices): ```{r label, opt=…} with any indentation (or a
// > quote) before it, up to a line of the same indentation and as many backticks alone.
// Another line of backticks inside is code (a string that holds one) when that closing
// line comes later with no chunk opening before it; otherwise it closes the chunk, where
// knitr stops with an error. A line that opens a chunk with the same fence starts the
// next one, as when a closing line is missing. ```r, ```{=html} and ```{{r}} only show code.
const CHUNK_BEGIN = /^([\t >]*```+)\s*\{([a-zA-Z0-9_]+)( *[ ,].*)?\}\s*$/;
const CHUNK_END = /^[\t >]*```+\s*$/;

function chunksOf(lines: string[]): Chunk[] {
  const out: Chunk[] = [];
  for (let i = 0; i < lines.length; i++) {
    const m = CHUNK_BEGIN.exec(lines[i]);
    if (!m) continue;
    const fence = m[1];
    const then = (l: string, rest: RegExp) => l.startsWith(fence) && rest.test(l.slice(fence.length));
    const closes = (l: string) => then(l, /^\s*$/);
    let end = i + 1;
    let next = false;
    for (; end < lines.length; end++) {
      const l = lines[end];
      if (CHUNK_BEGIN.test(l) && then(l, /^\{/)) {
        next = true;
        break;
      }
      if (!CHUNK_END.test(l)) continue;
      if (closes(l)) break;
      let k = end + 1;
      while (k < lines.length && !closes(lines[k])) k++;
      if (k === lines.length || lines.slice(end + 1, k).some((b) => then(b, /^`*\{/))) break;
    }
    const indent = fence.replace(/`+$/, "");
    const close = next ? end - 1 : end;
    out.push({ engine: m[2].toLowerCase(), header: lines[i], indent, open: i, first: i + 1, last: end - 1, close });
    i = close;
  }
  return out;
}

// A chunk's lines of code without the indentation before its fence, as knitr runs them
// (a chunk inside a list item, say), one for each line of the document.
function chunkCode(lines: string[], c: Chunk): string[] {
  return lines.slice(c.first, c.last + 1).map((l) => (c.indent && l.startsWith(c.indent) ? l.slice(c.indent.length) : l));
}

// Lines of chunk options (#| or --|, as knitr reads them in any engine).
const OPTION_LINE = /^[\t >]*(#|--)\|/;

// An option line's value as YAML reads it: without its quotes, or without a comment
// after it (eval: false # slow).
function yamlValue(v: string): string {
  const q = /^(["'])(.*?)\1(?:\s+#.*)?$/.exec(v);
  return q ? q[2] : v.replace(/\s+#.*$/, "");
}

// A chunk option's value as written, in an option line at its top (--| connection: db)
// or in its header (connection=db, connection="db"), its quotes taken off, and in an
// option line a comment after it; null when the chunk doesn't set it. As in knitr, an option line wins over the
// header, and in the header only what's outside quotes is an option (a caption that
// mentions connection=db isn't one).
function chunkOption(lines: string[], c: Chunk, key: string): string | null {
  const k = key.replace(/\./g, "\\.");
  const unquote = (v: string) => v.replace(/^(["'])(.*)\1$/, "$2");
  for (let i = c.first; i <= c.last && OPTION_LINE.test(lines[i]); i++) {
    const m = new RegExp(`^[\\t >]*(?:#|--)\\|\\s*${k}\\s*:\\s*(.*?)\\s*$`).exec(lines[i]);
    if (m) return yamlValue(m[1]);
  }
  // The header with what's inside quotes blanked out, the same length, to find the key.
  const masked = c.header.replace(/"(?:[^"\\]|\\.)*"|'(?:[^'\\]|\\.)*'/g, (q) => q[0] + "_".repeat(q.length - 2) + q[0]);
  const m = new RegExp(`[{\\s,]${k}\\s*=\\s*("[^"]*"|'[^']*'|[^\\s,}]+)`).exec(masked);
  if (!m) return null;
  const at = m.index + m[0].length - m[1].length;
  return unquote(c.header.slice(at, at + m[1].length));
}

// What `corral send` gets for code of a chunk, or null (with the reason in the status
// bar) when it can't run. SQL runs as knitr runs it: on the connection the chunk names,
// in R; or else with DuckDB over the session's data frames, as a .sql file, in R when
// the document has R chunks (in Python when it has only Python ones). Its option lines
// aren't SQL, so they don't go, and its output.var names the result, as Corral's
// `-- name:` line.
function chunkSend(lines: string[], chunks: Chunk[], c: Chunk, code: string): string[] | null {
  const lang = CHUNK_LANG[c.engine];
  if (lang !== "sql") return ["--lang", lang, "--", code];
  const con = chunkOption(lines, c, "connection");
  const within = chunks.some((x) => x.engine === "r") ? "r" : chunks.some((x) => x.engine === "python") ? "python" : null;
  const where = con !== null ? ["--connection", con] : within ? ["--in", within] : [];
  const result = chunkOption(lines, c, "output.var");
  if (result !== null && !/^[A-Za-z_][A-Za-z0-9_.]*$/.test(result)) {
    editor.setStatus(tr(`Corral: output.var ${result} isn't a name`, `Corral: output.var ${result} no es un nombre`));
    return null;
  }
  const sql = code.split("\n");
  while (sql.length && OPTION_LINE.test(sql[0])) sql.shift();
  const text = sql.join("\n");
  return ["--lang", "sql", ...where, "--", result ? `-- name: ${result}\n${text}` : text];
}

// What counts as a blank line in a chunk's language: in SQL a comment belongs to the
// statement under it (-- name: x).
function blankIn(lang: string): (l: string) => boolean {
  return lang === "sql" ? (l: string) => l.trim() === "" : isBlank;
}

// The first line of code of the next chunk that runs here, after `line`; null if none.
function nextChunkLine(lines: string[], chunks: Chunk[], line: number): number | null {
  for (const c of chunks) {
    if (c.open <= line || !CHUNK_LANG[c.engine]) continue;
    const blank = blankIn(CHUNK_LANG[c.engine]);
    for (let i = c.first; i <= c.last; i++) if (!blank(lines[i])) return i;
  }
  return null;
}

async function moveTo(buf: number, line: number): Promise<void> {
  const pos = await editor.getLineStartPosition(line);
  if (pos !== null) editor.setBufferCursor(buf, pos);
}

function notRun(engine: string): string {
  return tr(`Corral: a {${engine}} chunk doesn't run in Corral's consoles; {r}, {python} and {sql} do`,
            `Corral: un chunk {${engine}} no corre en las consolas de Corral; {r}, {python} y {sql} sí`);
}

async function toNextChunk(buf: number, lines: string[], chunks: Chunk[], line: number): Promise<void> {
  const next = nextChunkLine(lines, chunks, line);
  if (next === null) {
    editor.setStatus(tr("Corral: no chunk below", "Corral: no hay un chunk más abajo"));
    return;
  }
  await moveTo(buf, next);
  editor.setStatus(tr("Corral: on the next chunk", "Corral: en el chunk siguiente"));
}

// Ctrl+R in a document: the selection, or the statement under the cursor, in the console
// of its chunk's language, then on to the next statement or the next chunk. On the text
// between chunks it only moves to the next chunk.
async function runLineInDocument(buf: number, cur: CursorInfo): Promise<void> {
  const lines = (await editor.getBufferText(buf)).split("\n");
  const chunks = chunksOf(lines);
  if (cur.selection && cur.selection.end > cur.selection.start) {
    const text = await editor.getBufferText(buf, cur.selection.start, cur.selection.end);
    const from = (await editor.getBufferText(buf, 0, cur.selection.start)).split("\n").length - 1;
    const to = from + text.replace(/\n+$/, "").split("\n").length - 1;
    const c = chunks.find((c) => c.first <= from && to <= c.last);
    if (!c || !CHUNK_LANG[c.engine]) {
      editor.setStatus(tr("Corral: select code inside one chunk", "Corral: selecciona código dentro de un chunk"));
      return;
    }
    const code = CHUNK_LANG[c.engine] === "python" ? dedent(text) : text;
    const args = code.trim() ? chunkSend(lines, chunks, c, code) : null;
    if (args && (await runCorral(["send", ...args])))
      editor.setStatus(tr("Corral: selection sent to the console", "Corral: selección enviada a la consola"));
    return;
  }
  const at = cur.line;
  if (at === null) return;
  const c = chunks.find((c) => c.open <= at && at <= c.last);
  if (!c) return await toNextChunk(buf, lines, chunks, at);
  const lang = CHUNK_LANG[c.engine];
  if (!lang) {
    editor.setStatus(notRun(c.engine));
    return;
  }
  const code = chunkCode(lines, c);
  const blank = blankIn(lang);
  let line = Math.max(at, c.first) - c.first;
  while (line < code.length - 1 && blank(code[line])) line++;
  if (!code.length || blank(code[line])) return await toNextChunk(buf, lines, chunks, c.close);

  const [first, last] = lang === "sql" ? sqlStatementAt(code, line) : lang === "python" ? pyStatementAt(code, line) : statementAt(code, line);
  const args = chunkSend(lines, chunks, c, code.slice(first, last + 1).join("\n"));
  if (!args) return;
  const ok = await runCorral(["send", ...args]);

  let next = last + 1;
  while (next < code.length && blank(code[next])) next++;
  const target = next < code.length ? c.first + next : nextChunkLine(lines, chunks, c.close) ?? Math.min(c.close, lines.length - 1);
  await moveTo(buf, target);
  if (ok) {
    const n = last - first + 1;
    const s = n === 1 ? "" : "s";
    editor.setStatus(tr(`Corral: ${n} line${s} sent to the console`, `Corral: ${n} línea${s} enviada${s} a la consola`));
  }
}

// Chunks in order, as F5 runs a script: the code of consecutive R or Python chunks as one
// copy (source(echo = TRUE), %run -i), each SQL chunk as one corral_sql() call. A chunk
// in another engine ({bash}) is left out, and the status says so.
// A chunk knitr leaves out when it renders: eval set to false (eval=FALSE in its header,
// #| eval: false at its top). Only a plain false: a value R works out (eval=!on_ci) runs,
// since the editor can't tell what it is.
function notEvaluated(lines: string[], c: Chunk): boolean {
  const v = chunkOption(lines, c, "eval");
  return v !== null && /^(false|False|FALSE|F)$/.test(v.trim());
}

async function runChunks(lines: string[], chunks: Chunk[], list: Chunk[], path: string, done: string): Promise<void> {
  const pieces: { c: Chunk; lang: string; code: string }[] = [];
  const left: string[] = [];
  let off = 0;
  for (const c of list) {
    // F5 and F7 run what the document runs; F6 or Ctrl+R still run such a chunk.
    if (notEvaluated(lines, c)) {
      off++;
      continue;
    }
    const lang = CHUNK_LANG[c.engine];
    if (!lang) {
      if (!left.includes(c.engine)) left.push(c.engine);
      continue;
    }
    const code = chunkCode(lines, c).join("\n");
    if (!code.trim()) continue;
    const prev = pieces[pieces.length - 1];
    if (prev && prev.lang === lang && lang !== "sql") prev.code += "\n" + code;
    else pieces.push({ c, lang, code });
  }
  if (!pieces.length) {
    editor.setStatus(tr("Corral: no chunk to run", "Corral: no hay chunks para ejecutar"));
    return;
  }
  for (const p of pieces) {
    const args = p.lang === "sql" ? chunkSend(lines, chunks, p.c, p.code) : ["--lang", p.lang, "--source", "--name", path, "--", p.code];
    if (!args || !(await runCorral(["send", ...args]))) return;
  }
  const engines = left.map((e) => `{${e}}`).join(", ");
  editor.setStatus(done + (left.length ? tr(`; ${engines} left out`, `; ${engines} quedaron fuera`) : "")
    + (off ? tr(`; ${off} with eval: false left out`, `; ${off} con eval: false quedaron fuera`) : ""));
}

async function runCorral(args: string[]): Promise<boolean> {
  const res = await editor.spawnProcess("corral", args);
  if (res.exit_code !== 0) {
    const msg = (res.stderr || res.stdout || "").trim().split("\n").pop() || tr("corral failed", "corral falló");
    editor.setStatus("Corral: " + msg.replace(/^corral:\s*/, ""));
    return false;
  }
  return true;
}

registerHandler("corral_run_line", async function () {
  try {
    const buf = editor.getActiveBufferId();
    const cur = editor.getPrimaryCursor();
    if (!cur) return;
    if (isDocument(editor.getBufferPath(buf) || "")) return await runLineInDocument(buf, cur);

    const lang = await sendArgs(buf);
    if (!lang) return;
    const python = lang[1] === "python";
    const sql = lang[1] === "sql";
    // In SQL a comment above a statement belongs to it (-- name: x): only empty lines are skipped.
    const blank = sql ? (l: string) => l.trim() === "" : isBlank;
    if (cur.selection && cur.selection.end > cur.selection.start) {
      let text = await editor.getBufferText(buf, cur.selection.start, cur.selection.end);
      if (python) text = dedent(text);
      if (text.trim() && (await runCorral(["send", ...lang, "--", text])))
        editor.setStatus(tr("Corral: selection sent to the console", "Corral: selección enviada a la consola"));
      return;
    }
    if (cur.line === null) return;

    const lines = (await editor.getBufferText(buf)).split("\n");
    let line = cur.line;
    // On a blank or comment line, run the next statement (like Positron).
    while (line < lines.length - 1 && blank(lines[line])) line++;
    if (blank(lines[line])) return;

    const [first, last] = sql ? sqlStatementAt(lines, line) : python ? pyStatementAt(lines, line) : statementAt(lines, line);
    const text = lines.slice(first, last + 1).join("\n");
    const ok = await runCorral(["send", ...lang, "--", text]);

    let next = last + 1;
    while (next < lines.length && blank(lines[next])) next++;
    if (next >= lines.length) next = Math.min(last + 1, lines.length - 1);
    const pos = await editor.getLineStartPosition(next);
    if (pos !== null) editor.setBufferCursor(buf, pos);
    if (ok) {
      const n = last - first + 1;
      const s = n === 1 ? "" : "s";
      editor.setStatus(tr(`Corral: ${n} line${s} sent to the console`, `Corral: ${n} línea${s} enviada${s} a la consola`));
    }
  } catch (e) {
    editor.setStatus("Corral: " + String(e));
  }
});

registerHandler("corral_run_file", async function () {
  try {
    const buf = editor.getActiveBufferId();
    const text = await editor.getBufferText(buf);
    if (!text.trim()) return;
    const path = editor.getBufferPath(buf) || "script";
    if (isDocument(path)) {
      const lines = text.split("\n");
      const chunks = chunksOf(lines);
      return await runChunks(lines, chunks, chunks, path,
        tr("Corral: every chunk sent to the console", "Corral: todos los chunks enviados a la consola"));
    }
    const lang = await sendArgs(buf);
    if (!lang) return;
    // A .sql file goes as one corral_sql() call; R and Python files are run as a copy.
    const how = lang[1] === "sql" ? [] : ["--source", "--name", path];
    if (await runCorral(["send", ...lang, ...how, "--", text]))
      editor.setStatus(tr("Corral: whole file sent to the console", "Corral: archivo completo enviado a la consola"));
  } catch (e) {
    editor.setStatus("Corral: " + String(e));
  }
});

// The chunk under the cursor, whole, in the console of its language; then on to the next.
registerHandler("corral_run_chunk", async function () {
  try {
    const buf = editor.getActiveBufferId();
    const cur = editor.getPrimaryCursor();
    if (!cur || cur.line === null) return;
    const at = cur.line;
    if (!isDocument(editor.getBufferPath(buf) || "")) {
      editor.setStatus(tr("Corral: chunks are in .qmd and .Rmd documents; F5 runs the whole file", "Corral: los chunks están en documentos .qmd y .Rmd; F5 ejecuta el archivo completo"));
      return;
    }
    const lines = (await editor.getBufferText(buf)).split("\n");
    const chunks = chunksOf(lines);
    const c = chunks.find((c) => c.open <= at && at <= c.close);
    if (!c) {
      editor.setStatus(tr("Corral: the cursor isn't in a chunk", "Corral: el cursor no está en un chunk"));
      return;
    }
    if (!CHUNK_LANG[c.engine]) {
      editor.setStatus(notRun(c.engine));
      return;
    }
    const code = chunkCode(lines, c).join("\n");
    if (code.trim()) {
      const args = chunkSend(lines, chunks, c, code);
      if (!args || !(await runCorral(["send", ...args]))) return;
    }
    const next = nextChunkLine(lines, chunks, c.close);
    if (next !== null) await moveTo(buf, next);
    editor.setStatus(tr("Corral: chunk sent to the console", "Corral: chunk enviado a la consola"));
  } catch (e) {
    editor.setStatus("Corral: " + String(e));
  }
});

// The chunks above the cursor, in order: to rebuild the session a chunk needs.
registerHandler("corral_run_above", async function () {
  try {
    const buf = editor.getActiveBufferId();
    const cur = editor.getPrimaryCursor();
    if (!cur || cur.line === null) return;
    const at = cur.line;
    const path = editor.getBufferPath(buf) || "";
    if (!isDocument(path)) {
      editor.setStatus(tr("Corral: chunks are in .qmd and .Rmd documents; F5 runs the whole file", "Corral: los chunks están en documentos .qmd y .Rmd; F5 ejecuta el archivo completo"));
      return;
    }
    const lines = (await editor.getBufferText(buf)).split("\n");
    const chunks = chunksOf(lines);
    const here = chunks.find((c) => c.open <= at && at <= c.close);
    const limit = here ? here.open : at;
    await runChunks(lines, chunks, chunks.filter((c) => c.close < limit), path,
      tr("Corral: the chunks above sent to the console", "Corral: los chunks de arriba enviados a la consola"));
  } catch (e) {
    editor.setStatus("Corral: " + String(e));
  }
});

// Quarto's preview of the document in view, in the browser, rendered again each time
// you save; Quarto runs in the workspace's quarto tab (corral preview).
registerHandler("corral_preview", async function () {
  try {
    const path = editor.getBufferPath(editor.getActiveBufferId()) || "";
    if (!/\.(qmd|Rmd|rmd|md|ipynb)$/.test(path)) {
      editor.setStatus(tr("Corral: Quarto previews .qmd, .Rmd and .md documents", "Corral: Quarto muestra documentos .qmd, .Rmd y .md"));
      return;
    }
    if (await runCorral(["preview", path]))
      editor.setStatus(tr("Corral: Quarto's preview runs in the quarto tab and opens in the browser; save to update it",
                          "Corral: la vista previa de Quarto corre en la pestaña quarto y se abre en el navegador; guarda para actualizarla"));
  } catch (e) {
    editor.setStatus("Corral: " + String(e));
  }
});

// Quarto renders the file on disk: the document in view, with unsaved changes, is saved
// first, as Ctrl+S saves it. False when it still has them after 2 s.
async function savedFirst(id: number): Promise<boolean> {
  if (!editor.isBufferModified(id)) return true;
  editor.executeAction("save");
  for (let i = 0; i < 10 && editor.isBufferModified(id); i++) await editor.delay(200);
  return !editor.isBufferModified(id);
}

// Quarto's render of the document in view: the finished file, in its formats, written
// where Quarto writes it; its messages show in a popup over herdr (corral render).
registerHandler("corral_render", async function () {
  try {
    const id = editor.getActiveBufferId();
    const path = editor.getBufferPath(id) || "";
    if (!/\.(qmd|Rmd|rmd|md|ipynb)$/.test(path)) {
      editor.setStatus(tr("Corral: Quarto renders .qmd, .Rmd, .md and .ipynb documents", "Corral: Quarto renderiza documentos .qmd, .Rmd, .md e .ipynb"));
      return;
    }
    if (!(await savedFirst(id))) {
      editor.setStatus(tr("Corral: the document has unsaved changes the editor could not save", "Corral: el documento tiene cambios que el editor no pudo guardar"));
      return;
    }
    await runCorral(["render", "--popup", path]);
  } catch (e) {
    editor.setStatus("Corral: " + String(e));
  }
});

// The HTML in view, or the one Quarto rendered from the document in view, in the browser
// (corral open).
registerHandler("corral_open_html", async function () {
  try {
    const path = editor.getBufferPath(editor.getActiveBufferId()) || "";
    if (!path) {
      editor.setStatus(tr("Corral: open an HTML file, or a document rendered to HTML", "Corral: abre un archivo HTML, o un documento renderizado a HTML"));
      return;
    }
    await runCorral(["open", path]);
  } catch (e) {
    editor.setStatus("Corral: " + String(e));
  }
});

// Scratch files: Fresh does not let outside programs read unsaved buffers, so
// mirror each Corral scratch buffer to ".live.R" next to it (".live.py" for a
// Python draft, so the two drafts of a session don't overwrite each other). `corral script
// --save/--read` (and Claude) read that copy. It is written when typing
// pauses for 0.4 s (at least every 2 s while typing goes on) and when the
// buffer shows up.
const mirrored: Record<string, string> = {};
const dirty: Record<number, boolean> = {};
let mirrorTimer = -1;
let dirtySince = 0;

function scratchCopy(id: number): [string, string] | null {
  const path = editor.getBufferPath(id) || "";
  if (!isScratch(path)) return null;
  return [path, path.replace(/(draft|borrador)\.(R|py)$/, ".live.$2")];
}

async function mirror(id: number): Promise<void> {
  const paths = scratchCopy(id);
  if (!paths) return;
  const [path, copy] = paths;
  const text = await editor.getBufferText(id);
  if (mirrored[path] === text && editor.fileExists(copy)) return;
  mirrored[path] = text;
  // writeFile only creates new files; replaceFile overwrites.
  editor.replaceFile(copy, text);
}

registerHandler("corral_scratch_modified", function (args: { buffer_id: number }) {
  if (!scratchCopy(args.buffer_id)) return;
  dirty[args.buffer_id] = true;
  const now = Date.now();
  if (mirrorTimer >= 0) {
    if (now - dirtySince >= 2000) return; // typing goes on: let the pending write happen
    editor.clearInterval(mirrorTimer);
  } else {
    dirtySince = now;
  }
  mirrorTimer = editor.setTimeout(400, "corral_mirror_scratch");
});
editor.on("buffer_modified", "corral_scratch_modified");

registerHandler("corral_mirror_scratch", async function () {
  mirrorTimer = -1;
  for (const key of Object.keys(dirty)) {
    delete dirty[Number(key)];
    try {
      await mirror(Number(key));
    } catch (e) {
      // A failed copy is retried on the next edit.
    }
  }
});

// Ctrl+S: a Corral scratch file is temporary, so saving it means choosing a place
// in the project. Fresh's own "Save as" would start in the scratch folder, so ask
// for the name here, starting from the project folder.
registerHandler("corral_save", async function () {
  try {
    const id = editor.getActiveBufferId();
    const path = editor.getBufferPath(id) || "";
    if (!isScratch(path)) {
      editor.executeAction("save");
      return;
    }
    const project = projectOf(path);
    const answer = await editor.prompt(tr("Save in the project: ", "Guardar en el proyecto: "), project + "/");
    if (!answer || !answer.trim() || answer.trim() === project + "/") return;
    let target = answer.trim();
    if (!target.startsWith("/")) target = project + "/" + target;
    if (!/\.[A-Za-z0-9]+$/.test(target)) target += ".R";
    if (editor.fileExists(target)) {
      const confirm = await editor.prompt(tr(`${target} already exists. Replace it? (y/n): `, `${target} ya existe. ¿Reemplazarlo? (s/n): `), "");
      if (!confirm || !/^[sy]/i.test(confirm.trim())) {
        editor.setStatus(tr("Corral: not saved", "Corral: no se guardó"));
        return;
      }
    }
    // The save is confirmed later (Fresh can still refuse it, e.g. when the file
    // is open in another Fresh): only claim success once the buffer moved there.
    if (!editor.saveBufferToPath(id, target)) {
      editor.setStatus(tr("Corral: could not save to ", "Corral: no pude guardar en ") + target);
      return;
    }
    for (let i = 0; i < 10; i++) {
      await editor.delay(200);
      if (editor.getBufferPath(id) === target) {
        editor.setStatus(tr("Corral: saved to ", "Corral: guardado en ") + target);
        return;
      }
    }
  } catch (e) {
    editor.setStatus("Corral: " + String(e));
  }
});

// <- and |> are R's; in a Python or SQL file the keys do nothing.
registerHandler("corral_insert_assign", async function () {
  if (["python", "sql"].includes(langOf(editor.getBufferPath(editor.getActiveBufferId()) || "") || "")) return;
  editor.insertAtCursor(" <- ");
});

registerHandler("corral_insert_pipe", async function () {
  if (["python", "sql"].includes(langOf(editor.getBufferPath(editor.getActiveBufferId()) || "") || "")) return;
  editor.insertAtCursor(" |> ");
});

// The editor follows herdr's theme: `corral theme` writes themes/corral.json.
try {
  editor.applyTheme("corral");
} catch (e) {
  // No Corral theme yet: keep whatever theme is configured.
}

// Live: when herdr's config changes (you switched its theme), regenerate the
// Corral palette; when the Corral theme file changes, reload it here. Both
// folders are watched (a file replaced by a rename would lose a file watch).
const homeDir = editor.getEnv("HOME") || "";
const herdrConfig = editor.getEnv("HERDR_CONFIG_PATH")
  || ((editor.getEnv("XDG_CONFIG_HOME") || homeDir + "/.config") + "/herdr/config.toml");
const themesDir = editor.getThemesDir();
let lastHerdrConfig: string | null = null;
let lastCorralTheme: string | null = null;
let syncing = false;
let themePending = false;
registerHandler("corral_theme_sync", async function () {
  themePending = false;
  if (syncing) {
    // Busy with the previous change: look again once it is done.
    themePending = true;
    editor.setTimeout(300, "corral_theme_sync");
    return;
  }
  syncing = true;
  try {
    const herdr = editor.readFile(herdrConfig);
    if (herdr !== null && lastHerdrConfig !== null && herdr !== lastHerdrConfig) {
      await editor.spawnProcess("corral", ["theme"]);
    }
    if (herdr !== null) lastHerdrConfig = herdr;
    const theme = editor.readFile(themesDir + "/corral.json");
    if (theme !== null && lastCorralTheme !== null && theme !== lastCorralTheme) {
      editor.reloadThemes();
      editor.applyTheme("corral");
    }
    if (theme !== null) lastCorralTheme = theme;
  } catch (e) {
    // Try again on the next tick.
  } finally {
    syncing = false;
  }
});
const watches: Record<number, string> = {};  // handle -> the file it is for
registerHandler("corral_theme_watch", function (args: { handle: number; path: string }) {
  const file = watches[args.handle];
  if (!file || !(args.path === file || args.path.endsWith("/" + file.split("/").pop()))) return;
  if (themePending) return;
  themePending = true;
  editor.setTimeout(150, "corral_theme_sync");  // one sync for a burst of writes
});
editor.on("path_changed", "corral_theme_watch");
(async function () {
  let watching = 0;
  for (const file of [herdrConfig, themesDir + "/corral.json"]) {
    try {
      watches[await editor.watchPath(file.slice(0, file.lastIndexOf("/")))] = file;
      watching++;
    } catch (e) {
      // Folder missing: covered by the slow check below.
    }
  }
  editor.setTimeout(10, "corral_theme_sync");  // remember the current contents
  if (watching < 2) editor.setInterval(5000, "corral_theme_sync");
})();

// Open the folder view the first time a Corral scratch file shows up, then
// give the focus back to the code.
const explorerShown: Record<string, boolean> = {};
registerHandler("corral_show_explorer", async function () {
  try {
    const path = editor.getBufferPath(editor.getActiveBufferId()) || "";
    if (!isScratch(path) || explorerShown[path]) return;
    explorerShown[path] = true;
    editor.executeAction("focus_file_explorer");
    await editor.delay(50);
    editor.executeAction("focus_editor");
  } catch (e) {
    // The folder view is a convenience; never break the editor over it.
  }
});
editor.on("buffer_activated", "corral_show_explorer");
editor.on("after_file_open", "corral_show_explorer");
editor.on("ready", "corral_show_explorer");
editor.setTimeout(800, "corral_show_explorer");  // the file Fresh opened at start

// A scratch buffer that shows up gets its copy right away, and its folder is
// watched for text sent from the terminal (`corral script --write`).
registerHandler("corral_scratch_shown", async function (args?: { buffer_id: number }) {
  try {
    const id = args && typeof args.buffer_id === "number" ? args.buffer_id : editor.getActiveBufferId();
    await mirror(id);
    const paths = scratchCopy(id);
    if (paths) await watchScratch(paths[0]);
  } catch (e) {
    // Retried on the next edit.
  }
});
editor.on("buffer_activated", "corral_scratch_shown");
editor.on("after_file_open", "corral_scratch_shown");
editor.setTimeout(800, "corral_scratch_shown");

// Text sent to the draft from the terminal: Fresh doesn't let other programs
// change an unsaved buffer, so `corral script --write` leaves a request in
// the draft's folder (.request.json) and this applies it to the buffer as one
// edit (Ctrl+Z undoes it), then answers in .reply.json. "open" (from
// `corral switch`) opens the other language's draft in a tab, or shows it, and
// "active" (from `corral preview` and `corral render`) answers with the file in view.
const scratchWatches: Record<number, string> = {}; // watch handle -> draft folder
const watchedFolders: Record<string, boolean> = {};
let lastRequest = "";

async function watchScratch(path: string): Promise<void> {
  const folder = path.slice(0, path.lastIndexOf("/"));
  if (watchedFolders[folder]) return;
  watchedFolders[folder] = true;
  try {
    scratchWatches[await editor.watchPath(folder)] = folder;
  } catch (e) {
    delete watchedFolders[folder];
  }
}

registerHandler("corral_scratch_request", async function (args: { handle: number; path: string }) {
  const folder = scratchWatches[args.handle];
  if (!folder || !args.path.endsWith("/.request.json")) return;
  let req: { id?: string; mode?: string; text?: string; file?: string };
  try {
    req = JSON.parse(editor.readFile(folder + "/.request.json") || "");
  } catch (e) {
    return; // not there anymore, or still being written
  }
  if (!req.id || req.id === lastRequest) return;
  lastRequest = req.id;
  let ok = false;
  let msg = "";
  let path = "";
  try {
    const names = req.file && SCRATCH_NAME.test(req.file) ? [req.file] : ["draft.R", "borrador.R", "draft.py", "borrador.py"];
    const id = names.map((name) => editor.findBufferByPath(folder + "/" + name)).find((b) => b) || 0;
    if (req.mode === "active") {
      // The file in view (`corral preview` from the palette previews it); "save" (a
      // person's `corral render`) saves a document with unsaved changes first.
      const active = editor.getActiveBufferId();
      path = editor.getBufferPath(active) || "";
      ok = req.text !== "save" || !/\.(qmd|Rmd|rmd|md|ipynb)$/.test(path) || await savedFirst(active);
      if (!ok) msg = tr("the document has unsaved changes the editor could not save", "el documento tiene cambios que el editor no pudo guardar");
    } else if (req.mode === "open") {
      // The draft of the console now in view: show its tab, or open it next to the other one.
      ok = id ? editor.showBuffer(id) : editor.openFile(folder + "/" + names[0], null, null);
      if (!ok) msg = tr("the editor could not open the draft", "el editor no pudo abrir el borrador");
    } else if (!id) {
      msg = tr("the draft is not open in the editor (if you saved it in the project, edit that file)",
        "el borrador no está abierto en el editor (si lo guardaste en el proyecto, edita ese archivo)");
    } else {
      const len = editor.getBufferLength(id);
      let text = String(req.text || "");
      if (req.mode === "replace") {
        ok = await editor.replaceRange(id, 0, len, text);
      } else {
        // At the end, on a line of its own.
        const last = len > 0 ? await editor.getBufferText(id, len - 1, len) : "\n";
        if (!text.endsWith("\n")) text += "\n";
        ok = await editor.replaceRange(id, len, len, (last === "\n" ? "" : "\n") + text);
      }
      if (ok) {
        await mirror(id); // the plugin's own edits fire no buffer_modified
        editor.setStatus(tr("Corral: text from the terminal was written to the draft (Ctrl+Z undoes it)",
          "Corral: se escribió en el borrador desde la terminal (Ctrl+Z lo deshace)"));
      }
      else msg = tr("the editor did not accept the change", "el editor no aceptó el cambio");
    }
  } catch (e) {
    msg = String(e);
  }
  editor.replaceFile(folder + "/.reply.json", JSON.stringify({ id: req.id, ok, msg, path }));
});
editor.on("path_changed", "corral_scratch_request");

// Fresh's own "Save as" (File menu) starts in the scratch folder. A file saved
// there under another name would stay hidden, git-ignored and be deleted in two
// days, so move it to the project with the same name.
registerHandler("corral_after_save", async function (args: { path: string; buffer_id: number }) {
  try {
    const path = args.path || "";
    const name = path.split("/").pop() || "";
    if (!inScratchFolder(path) || SCRATCH_NAME.test(name) || name.startsWith(".")) return;
    const target = projectOf(path) + "/" + name;
    if (editor.fileExists(target)) {
      editor.setStatus(tr(`Corral: ${name} stayed in the draft's folder because it already exists in the project; use Ctrl+S to choose another name`,
        `Corral: ${name} quedó en la carpeta del borrador porque ya existe en el proyecto; usa Ctrl+S para elegir otro nombre`));
      return;
    }
    if (!editor.saveBufferToPath(args.buffer_id, target)) return;
    for (let i = 0; i < 10; i++) {
      await editor.delay(200);
      if (editor.getBufferPath(args.buffer_id) === target) {
        await editor.spawnProcess("rm", ["-f", "--", path]);
        editor.setStatus(tr("Corral: saved in the project, ", "Corral: guardado en el proyecto, ") + target);
        return;
      }
    }
  } catch (e) {
    editor.setStatus("Corral: " + String(e));
  }
});
editor.on("after_file_save", "corral_after_save");

// The shortcut palette (also ctrl+b space in herdr): every Corral key, searchable.
registerHandler("corral_shortcuts", async function () {
  try {
    await editor.spawnProcess("corral", ["keys"]);
  } catch (e) {
    editor.setStatus("Corral: " + String(e));
  }
});

// Buttons, for whoever reaches for the mouse, as VS Code draws them: icons in the status
// bar (config.json places them: {corral:run} ▷ runs the line, {corral:file} ▷▷ the file
// or every chunk, {corral:keys} ≡ Corral opens Corral's palette), and on the opening line
// of each chunk of a document "▷ Run Cell │ Run Above". Each one does what its key does.
// A file Corral doesn't run shows none; `corral config editor_buttons off` hides them all.
const BUTTONS: [string, string, string][] = [
  ["run", "corral_run_line", tr("Corral: run line or selection", "Corral: ejecutar línea o selección")],
  ["file", "corral_run_file", tr("Corral: run file", "Corral: ejecutar archivo")],
  ["keys", "corral_shortcuts", tr("Corral: shortcuts and actions", "Corral: atajos y acciones")],
];
for (const [name, , title] of BUTTONS) editor.registerStatusBarElement(name, title);

function buttonsShown(path: string): boolean {
  return (isDocument(path) || langOf(path) !== null) && setting("editor_buttons") !== "off";
}

function buttonLabels(path: string): Record<string, string> {
  if (!buttonsShown(path)) return { run: "", file: "", keys: "" };
  return { run: "▷", file: "▷▷", keys: "≡ Corral" };
}

// The chunk buttons, drawn after the opening line ("```{r}"): their text, and where each
// button starts and ends in it. Every character in it takes one cell (▷ and │ too).
type Lens = { text: string; run: [number, number]; above: [number, number] };
function lens(): Lens {
  const run = tr("▷ Run Cell", "▷ Ejecutar chunk");
  const above = tr("Run Above", "Ejecutar arriba");
  const text = "  " + run + "  │  " + above;
  const r = 2;
  const a = r + run.length + 5;
  return { text, run: [r, r + run.length], above: [a, a + above.length] };
}

// The chunks whose opening line has the buttons, by buffer: each line's text, and the
// buttons as drawn there, so a click lands on what's on screen even after a change of language.
const lensLines: Record<number, { lines: Record<number, string>; lens: Lens }> = {};
// Each buffer's latest draw: one that was still reading the text when a newer one started
// (or the buttons were turned off) draws nothing.
const lensDraws: Record<number, number> = {};

// The cells a line takes on screen: a tab up to the next stop, East Asian wide characters
// two, combining marks none.
function cells(line: string, tab: number): number {
  let n = 0;
  for (const ch of line) {
    const c = ch.codePointAt(0) || 0;
    if (c === 9) n += tab - (n % tab);
    else if ((c >= 0x300 && c <= 0x36f) || (c >= 0x1ab0 && c <= 0x1aff) || (c >= 0x1dc0 && c <= 0x1dff) || (c >= 0x20d0 && c <= 0x20ff)
      || (c >= 0xfe00 && c <= 0xfe0f) || (c >= 0xfe20 && c <= 0xfe2f) || c === 0x200b || c === 0x200d) continue;
    else if ((c >= 0x1100 && c <= 0x115f) || (c >= 0x2e80 && c <= 0x303e) || (c >= 0x3041 && c <= 0x33ff) || (c >= 0x3400 && c <= 0x4dbf)
      || (c >= 0x4e00 && c <= 0x9fff) || (c >= 0xa000 && c <= 0xa4cf) || (c >= 0xac00 && c <= 0xd7a3) || (c >= 0xf900 && c <= 0xfaff)
      || (c >= 0xfe30 && c <= 0xfe4f) || (c >= 0xff00 && c <= 0xff60) || (c >= 0xffe0 && c <= 0xffe6) || (c >= 0x1f300 && c <= 0x1f64f)
      || (c >= 0x1f900 && c <= 0x1f9ff) || (c >= 0x20000 && c <= 0x3fffd)) n += 2;
    else n += 1;
  }
  return n;
}

// A string's length in UTF-8 bytes: Fresh places text by byte.
function utf8(s: string): number {
  let n = 0;
  for (const ch of s) {
    const c = ch.codePointAt(0) || 0;
    n += c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
  }
  return n;
}

async function drawLens(id: number): Promise<void> {
  const draw = (lensDraws[id] = (lensDraws[id] || 0) + 1);
  const path = editor.getBufferPath(id) || "";
  const lines = isDocument(path) && buttonsShown(path) ? (await editor.getBufferText(id)).split("\n") : null;
  if (lensDraws[id] !== draw) return;
  editor.removeVirtualTextsByPrefix(id, "corral-lens-");
  delete lensLines[id];
  if (!lines) return;
  const drawn = lens();
  const text = drawn.text;
  const shown: Record<number, string> = {};
  let byte = 0;
  const starts: number[] = [];
  for (const l of lines) {
    starts.push(byte);
    byte += utf8(l) + 1;
  }
  for (const c of chunksOf(lines)) {
    if (!CHUNK_LANG[c.engine]) continue;
    const at = starts[c.open] + utf8(lines[c.open]);
    editor.addVirtualTextStyled(id, "corral-lens-" + c.open, at, text, { fg: "editor.line_number_fg" }, true);
    shown[c.open] = lines[c.open];
  }
  lensLines[id] = { lines: shown, lens: drawn };
}

async function refreshButtons(id: number): Promise<void> {
  const labels = buttonLabels(editor.getBufferPath(id) || "");
  for (const [name] of BUTTONS) editor.setStatusBarValue(id, name, labels[name]);
  await drawLens(id);
}

registerHandler("corral_buttons", async function (args?: { buffer_id: number }) {
  try {
    await refreshButtons(args && typeof args.buffer_id === "number" ? args.buffer_id : editor.getActiveBufferId());
  } catch (e) {
    // The buttons are a convenience; the keys still work.
  }
});

// After a change of setting, every open file: a document in the other split too.
registerHandler("corral_buttons_all", async function () {
  langCache = [-Infinity, "en"];  // a change of language shows on the buttons right away
  for (const b of editor.listBuffers()) {
    if (!b.path) continue;
    try {
      await refreshButtons(b.id);
    } catch (e) {
      // The buttons are a convenience; the keys still work.
    }
  }
});
let settingTimer = -1;
function refreshAllSoon(): void {
  if (settingTimer >= 0) editor.clearInterval(settingTimer);
  settingTimer = editor.setTimeout(150, "corral_buttons_all");  // one refresh for a burst of writes
}
editor.on("buffer_activated", "corral_buttons");
editor.on("after_file_open", "corral_buttons");
editor.on("after_file_save", "corral_buttons");  // a draft saved as .qmd becomes a document
editor.on("ready", "corral_buttons");
editor.setTimeout(800, "corral_buttons");  // the file Fresh opened at start

// An edit can open, close or move a chunk: its buttons follow, once typing pauses.
let lensTimer = -1;
registerHandler("corral_lens_edited", function (args: { buffer_id: number }) {
  if (!lensLines[args.buffer_id] && !isDocument(editor.getBufferPath(args.buffer_id) || "")) return;
  if (lensTimer >= 0) editor.clearInterval(lensTimer);
  lensTimer = editor.setTimeout(300, "corral_buttons");
});
editor.on("buffer_modified", "corral_lens_edited");

// Turned on or off from the palette while the editor is open: shown or hidden right away.
let buttonsWatch = -1;
registerHandler("corral_buttons_setting", function (args: { handle: number; path: string }) {
  if (args.handle !== buttonsWatch || !args.path.endsWith("config.json")) return;
  refreshAllSoon();
});
editor.on("path_changed", "corral_buttons_setting");
editor.watchPath(corralConfigDir).then((h: number) => { buttonsWatch = h; }, () => {});

registerHandler("corral_button_clicked", async function (args: { plugin_name: string; token_name: string }) {
  if (args.plugin_name !== "corral") return;
  const button = BUTTONS.find(([name]) => name === args.token_name);
  if (!button) return;
  const run = (globalThis as any)[button[1]];
  if (typeof run === "function") await run();
});
editor.on("status_bar_token_clicked", "corral_button_clicked");

// Where a line's text starts on screen: after the gutter, which is a column for marks,
// the line numbers (two digits at least) and a space, or " │ " when the theme draws the
// separator (Corral's doesn't). Without line numbers, only the column for marks.
function textStart(contentX: number, lineCount: number): number {
  const cfg: any = editor.getConfig();
  if (cfg && cfg.editor && cfg.editor.line_numbers === false) return contentX + 1;
  let separator = true;
  try {
    const name = String((cfg && cfg.theme) || "").replace(/\.json$/, "");
    const theme: any = name ? editor.getThemeData(name) : null;
    if (theme && theme.chrome && theme.chrome.gutter_separator === false) separator = false;
  } catch (e) {
    // Fresh's own themes draw it.
  }
  return contentX + 1 + Math.max(2, String(lineCount).length) + (separator ? 3 : 1);
}

// A click after a chunk's opening line: on "Run Cell" it runs that chunk, on "Run Above"
// the chunks above it, as F6 and F7 do there. The cursor goes to the chunk first.
registerHandler("corral_lens_clicked", async function (a: {
  column: number; button: string; content_x: number; buffer_id: number | null; buffer_row: number | null; buffer_col: number | null;
}) {
  try {
    if (a.button !== "left" || a.buffer_id === null || a.buffer_row === null || a.buffer_col === null) return;
    const drawn = lensLines[a.buffer_id];
    const line = drawn ? drawn.lines[a.buffer_row] : undefined;
    if (!drawn || line === undefined || a.buffer_col < utf8(line)) return;
    const lines = (await editor.getBufferText(a.buffer_id)).split("\n");
    if (lines[a.buffer_row] !== line || a.buffer_id !== editor.getActiveBufferId()) return;  // edited since drawn
    // Fresh puts a space before inline text; the lens starts after it.
    const info = editor.getBufferInfo(a.buffer_id);
    const start = textStart(a.content_x, lines.length) + cells(line, info && info.tab_size > 0 ? info.tab_size : 4) + 1;
    const l = drawn.lens;
    // In a pane too narrow for the whole line, the lens wraps to the next row, where
    // columns no longer say which button is which: such a click runs nothing.
    const view = editor.getViewport();
    if (!view || start + l.text.length >= a.content_x + view.width) return;
    const x = a.column - start;
    const on = (r: [number, number]) => r[0] <= x && x < r[1];
    const handler = on(l.run) ? "corral_run_chunk" : on(l.above) ? "corral_run_above" : null;
    if (!handler) return;
    // The chunk runs from its own line, or not at all: never from wherever the cursor was.
    const pos = await editor.getLineStartPosition(a.buffer_row);
    if (pos === null || a.buffer_id !== editor.getActiveBufferId()) return;
    editor.setBufferCursor(a.buffer_id, pos);
    const run = (globalThis as any)[handler];
    if (typeof run === "function") await run();
  } catch (e) {
    editor.setStatus("Corral: " + String(e));
  }
});
editor.on("mouse_click", "corral_lens_clicked");

// Shown or hidden from the editor's own command palette too, as Corral's palette does it.
registerHandler("corral_buttons_toggle", async function () {
  try {
    const on = setting("editor_buttons") !== "off";
    if (!(await runCorral(["config", "editor_buttons", on ? "off" : "on"]))) return;
    refreshAllSoon();
    editor.setStatus(on ? tr("Corral: no buttons; the keys still run the code", "Corral: sin botones; las teclas siguen ejecutando el código")
      : tr("Corral: buttons to run the code, in the status bar and on each chunk", "Corral: botones para ejecutar el código, en la barra de estado y en cada chunk"));
  } catch (e) {
    editor.setStatus("Corral: " + String(e));
  }
});

// The palette's names, in the language the editor started with.
editor.registerCommand(tr("Corral: keyboard shortcuts", "Corral: atajos de teclado"),
  tr("All of Corral's shortcuts, searchable (ctrl+b space)", "Todos los atajos de Corral, con búsqueda (ctrl+b space)"), "corral_shortcuts", null);
editor.registerCommand(tr("Corral: show or hide the buttons", "Corral: mostrar u ocultar los botones"),
  tr("▷ and ▷▷ in the status bar, Run Cell and Run Above on each chunk (corral config editor_buttons)",
    "▷ y ▷▷ en la barra de estado, Ejecutar chunk y Ejecutar arriba en cada chunk (corral config editor_buttons)"), "corral_buttons_toggle", null);
editor.registerCommand(tr("Corral: run line or selection", "Corral: ejecutar línea o selección"),
  tr("Sends the code to the console (R or Python, depending on the file)", "Envía el código a la consola (R o Python, según el archivo)"), "corral_run_line", null);
editor.registerCommand(tr("Corral: run file", "Corral: ejecutar archivo"),
  tr("Runs the whole file in the console (R or Python, depending on the file)", "Ejecuta el archivo completo en la consola (R o Python, según el archivo)"), "corral_run_file", null);
editor.registerCommand(tr("Corral: run chunk", "Corral: ejecutar chunk"),
  tr("Sends the chunk under the cursor to the console of its language (Quarto, R Markdown)", "Envía el chunk bajo el cursor a la consola de su lenguaje (Quarto, R Markdown)"), "corral_run_chunk", null);
editor.registerCommand(tr("Corral: run chunks above", "Corral: ejecutar chunks de arriba"),
  tr("Sends the chunks above the cursor, in order (Quarto, R Markdown)", "Envía los chunks de arriba del cursor, en orden (Quarto, R Markdown)"), "corral_run_above", null);
editor.registerCommand(tr("Corral: Quarto preview", "Corral: vista previa de Quarto"),
  tr("Quarto's preview of the document in the browser, updated each time you save", "La vista previa de Quarto del documento en el navegador, al día cada vez que guardas"), "corral_preview", null);
editor.registerCommand(tr("Corral: Quarto render", "Corral: renderizar con Quarto"),
  tr("The finished document, in the formats it names, written by Quarto", "El documento terminado, en los formatos que indica, escrito por Quarto"), "corral_render", null);
editor.registerCommand(tr("Corral: open the HTML in the browser", "Corral: abrir el HTML en el navegador"),
  tr("This HTML file, or the one rendered from this document", "Este archivo HTML, o el renderizado de este documento"), "corral_open_html", null);
editor.registerCommand(tr("Corral: save", "Corral: guardar"),
  tr("Saves; for a temporary draft, asks where", "Guarda; en un borrador temporal, pregunta dónde"), "corral_save", null);
editor.registerCommand(tr("Corral: insert <-", "Corral: insertar <-"),
  tr("Inserts the assignment operator", "Inserta el operador de asignación"), "corral_insert_assign", null);
editor.registerCommand(tr("Corral: insert |>", "Corral: insertar |>"),
  tr("Inserts the native pipe", "Inserta el pipe nativo"), "corral_insert_pipe", null);
