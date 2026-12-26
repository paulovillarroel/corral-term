//! `corral _table FILE` (the table popup for View()): a table viewer that
//! asks DuckDB only for what is on screen. A page of rows, the count, a sort
//! or a search are single queries on the file, so a table of millions of rows
//! opens at once and costs no memory while you look at it.

use crate::env;
use crate::i18n::{thousands, tr};
use crate::json::{obj, Value};
use crate::mirador::{duck, sql_ident, sql_lit, table_source};
use crate::term::{out, width, Screen};
use crate::vars::{message_screen, Colors};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;
use std::time::Instant;

const PAGE: usize = 200;
const TOP: usize = 5; // first row of data on screen
const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";

struct Col {
    name: String,
    ty: String,
    numeric: bool,
}

impl AsRef<str> for Col {
    fn as_ref(&self) -> &str {
        &self.name
    }
}

/// term::clip with every control character as a space. All the viewer writes from the
/// table goes through it (cells, column names and types, filters with their values,
/// DuckDB's errors): an escape sequence there would reach the terminal and change what
/// it shows, or its title.
fn clip(s: &str, w: usize) -> String {
    crate::term::clip(&s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>(), w)
}

fn numeric(ty: &str) -> bool {
    let t = ty.to_uppercase();
    ["INT", "DOUBLE", "FLOAT", "DECIMAL", "REAL", "NUMERIC"].iter().any(|k| t.contains(k)) && !t.contains("INTERVAL")
}

/// A cell as text: NA for missing values, Inf, -Inf and NaN as R writes them,
/// numbers without noise.
fn fmt(v: &Value) -> String {
    match v {
        Value::Null => "NA".into(),
        Value::Bool(b) => if *b { "TRUE".into() } else { "FALSE".into() },
        Value::Num(n) if !n.is_finite() => r_nonfinite(*n).into(),
        Value::Num(n) if n.fract() == 0.0 && n.abs() < 1e15 => format!("{}", *n as i64),
        Value::Num(n) if n.abs() >= 1e15 || (n.abs() < 1e-4 && *n != 0.0) => format!("{n:.4e}"),
        Value::Num(n) => {
            let s = format!("{n:.4}");
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        }
        Value::Str(s) => s.replace(['\n', '\r', '\t'], " "),
        // A list or a struct, as JSON; an Inf in it would be written null.
        other => nonfinite_as_text(other.clone()).to_json(),
    }
}

enum Mode {
    Data,
    Row(usize),
    Summary(Vec<Col>, Vec<Vec<Value>>, usize),
}

struct Viewer {
    src: String,
    path: String,
    title: String,
    cols: Vec<Col>,
    all: usize,
    total: usize,
    filter: String,
    /// Column filters: (what you typed, its SQL), all applied together.
    conditions: Vec<(String, String)>,
    /// A prompt being typed: (is it a filter?, text).
    typing: Option<(bool, String)>,
    sort: Option<(usize, bool)>,
    cache_start: usize,
    cache: Vec<Vec<Value>>,
    widths: Vec<usize>,
    row: usize,
    col: usize,
    top: usize,
    first_col: usize,
    mode: Mode,
    status: String,
    colors: Colors,
    header_spans: Vec<(usize, usize, usize)>, // x from, x to, column
}

impl Viewer {
    fn open(path: &str, title: &str) -> Result<Viewer, String> {
        let src = table_source(path);
        let cols: Vec<Col> = columns(&src)?.arr().iter().map(|c| {
            let ty = c.get("column_type").str().unwrap_or("").to_string();
            Col { name: c.get("column_name").str().unwrap_or("").to_string(), numeric: numeric(&ty), ty }
        }).collect();
        let all = count(&format!("SELECT count(*) AS n FROM {src}"))?;
        let mut v = Viewer {
            src, path: path.into(), title: title.into(), cols, all, total: all, filter: String::new(), conditions: Vec::new(), typing: None, sort: None,
            cache_start: 0, cache: Vec::new(), widths: Vec::new(), row: 0, col: 0, top: 0, first_col: 0,
            mode: Mode::Data, status: String::new(), colors: Colors::load(), header_spans: Vec::new(),
        };
        v.fetch(0)?;
        Ok(v)
    }

    /// A query's error, or what happened when the file itself is gone.
    fn why(&self, error: String) -> String {
        if Path::new(&self.path).exists() {
            return error;
        }
        tr("This table's file is gone: a newer View() replaced it, or its session ended. q closes the viewer.",
           "El archivo de esta tabla ya no está: lo reemplazó un View() más nuevo, o terminó su sesión. q cierra el visor.").into()
    }

    fn where_clause(&self) -> String {
        where_sql(&self.conditions, &self.filter, &self.cols)
    }

    fn filtered(&self) -> bool {
        !self.filter.is_empty() || !self.conditions.is_empty()
    }

    /// Add a filter; if DuckDB rejects it, leave things as they were and say why.
    fn add_condition(&mut self, label: String, sql: String) {
        self.conditions.push((label, sql));
        let check = format!("SELECT count(*) AS n FROM {}{}", self.src, self.where_clause());
        if let Err(e) = count(&check) {
            self.conditions.pop();
            self.status = invalid_filter(&e);
            return;
        }
        self.requery();
    }

    fn order_clause(&self) -> String {
        match self.sort {
            Some((c, desc)) => order_sql(&self.cols[c].name, desc),
            None => String::new(),
        }
    }

    fn fetch(&mut self, offset: usize) -> Result<(), String> {
        let sql = format!("SELECT * FROM {}{}{} LIMIT {PAGE} OFFSET {offset}", self.src, self.where_clause(), self.order_clause());
        let rows = duck(&sql)?;
        self.cache = rows.arr().iter().map(|r| self.cols.iter().map(|c| r.get(&c.name).clone()).collect()).collect();
        self.cache_start = offset;
        // Widths from the names and this page's values.
        self.widths = self.cols.iter().enumerate().map(|(i, c)| {
            let longest = self.cache.iter().map(|r| width(&fmt(&r[i]))).max().unwrap_or(0);
            longest.max(width(&c.name) + 1).clamp(3, 32)
        }).collect();
        Ok(())
    }

    /// Make sure rows top..top+area are in the cache.
    fn ensure(&mut self, top: usize, area: usize) {
        let end = (top + area).min(self.total);
        if top >= self.cache_start && end <= self.cache_start + self.cache.len() {
            return;
        }
        let start = top.saturating_sub(PAGE / 4);
        if let Err(e) = self.fetch(start) {
            self.status = self.why(e);
        }
    }

    fn requery(&mut self) {
        let sql = format!("SELECT count(*) AS n FROM {}{}", self.src, self.where_clause());
        match count(&sql).and_then(|n| {
            self.total = n;
            self.fetch(0)
        }) {
            Ok(_) => {}
            Err(e) => self.status = self.why(e),
        }
        self.row = 0;
        self.top = 0;
    }

    fn render(&mut self, scr: &Screen) {
        let (cols, rows) = scr.size();
        let area = rows.saturating_sub(TOP + 1);
        // The body first: it may ask DuckDB for rows.
        let body = match self.mode {
            Mode::Data => {
                if self.row < self.top {
                    self.top = self.row;
                } else if self.row >= self.top + area {
                    self.top = self.row + 1 - area;
                }
                self.ensure(self.top, area);
                self.grid(cols, area)
            }
            Mode::Row(i) => {
                self.ensure(i, 1);
                self.row_view(i, cols, area)
            }
            Mode::Summary(..) => self.summary_view(cols, area),
        };
        let c = &self.colors;
        let mut f = String::from("\x1b[2J\x1b[H");
        let (all, ncols) = (thousands(self.all as u64), self.cols.len());
        let rows_word = if self.all == 1 { tr("row", "fila") } else { tr("rows", "filas") };
        let cols_word = if ncols == 1 { tr("column", "columna") } else { tr("columns", "columnas") };
        let count = if !self.filtered() {
            format!("{all} {rows_word} · {ncols} {cols_word}")
        } else {
            let shown = thousands(self.total as u64);
            trf!("{shown} of {all} {rows_word} · {ncols} {cols_word}", "{shown} de {all} {rows_word} · {ncols} {cols_word}")
        };
        f += &format!("\x1b[1;2H{}▸▸{RESET} {}{BOLD}{}{RESET}", c.accent, c.text, clip(&self.title, cols.saturating_sub(width(&count) + 8)));
        f += &format!("\x1b[1;{}H{}{count}{RESET}", cols.saturating_sub(width(&count)).max(1), c.muted);
        let mut info: Vec<String> = self.conditions.iter().map(|(label, _)| trf!("filter: {label}", "filtro: {label}")).collect();
        if !self.filter.is_empty() {
            info.push(trf!("searching “{}”", "buscando «{}»", self.filter));
        }
        if let Some((i, desc)) = self.sort {
            info.push(trf!("sort: {} {}", "orden: {} {}", self.cols[i].name, if desc { "▼" } else { "▲" }));
        }
        f += &format!("\x1b[2;2H{}{}{RESET}", c.dim, clip(&info.join(" · "), cols.saturating_sub(3)));
        f += &body;
        let hint = if let Some((is_filter, q)) = &self.typing {
            if *is_filter {
                trf!("filter: {q}▏  Enter applies · Esc cancels · e.g. mpg > 20 & cyl == 6, region %in% c(\"a\", \"b\")",
                     "filtro: {q}▏  Enter aplica · Esc cancela · p. ej. mpg > 20 & cyl == 6, region %in% c(\"a\", \"b\")")
            } else {
                trf!("/{q}▏  Enter to search · Esc cancels", "/{q}▏  Enter para buscar · Esc cancela")
            }
        } else if !self.status.is_empty() {
            self.status.clone()
        } else {
            match self.mode {
                Mode::Data => tr(
                    "/ search · f filter · = equal to the cell · x clear filters · s sort · Enter row · i summary · m Mirador · Shift+wheel columns · q close",
                    "/ buscar · f filtrar · = igual a la celda · x quitar filtros · s ordenar · Enter fila · i resumen · m Mirador · Shift+rueda columnas · q cerrar",
                ).into(),
                _ => tr("↑↓ move · Esc back · q close", "↑↓ mover · Esc volver · q cerrar").into(),
            }
        };
        f += &format!("\x1b[{rows};1H\x1b[2K {}{}{RESET}", c.dim, clip(&hint, cols.saturating_sub(2)));
        out(&f);
    }

    fn row_view(&self, i: usize, cols: usize, area: usize) -> String {
        let c = &self.colors;
        let values = self.cache.get(i.wrapping_sub(self.cache_start)).cloned().unwrap_or_default();
        let name_w = self.cols.iter().map(|c| width(&c.name)).max().unwrap_or(4).min(30);
        let mut f = format!("\x1b[3;2H{}{} {}{RESET}", c.muted, tr("Row", "Fila"), thousands(i as u64 + 1));
        for (n, (col, v)) in self.cols.iter().zip(values.iter()).enumerate().skip(self.top).take(area) {
            let y = TOP + 1 + n - self.top;
            let value = match v { Value::Num(x) if x.is_finite() => format!("{x}"), other => fmt(other) };
            f += &format!("\x1b[{y};3H{}{BOLD}{:<name_w$}{RESET}  {}{}{RESET}  {}{}{RESET}", c.text, clip(&col.name, name_w),
                          if matches!(v, Value::Null) { &c.dim } else { &c.text }, clip(&value, cols.saturating_sub(name_w + 20)),
                          c.dim, clip(&col.ty, 14));
        }
        f
    }

    fn summary_view(&self, cols: usize, area: usize) -> String {
        let c = &self.colors;
        let Mode::Summary(scols, srows, top) = &self.mode else { return String::new() };
        let widths: Vec<usize> = (0..scols.len()).map(|i| {
            srows.iter().map(|r| width(&fmt(&r[i]))).max().unwrap_or(0).max(width(&scols[i].name)).clamp(3, 24)
        }).collect();
        let mut f = format!("\x1b[3;2H{}{}{RESET}", c.muted, tr("DuckDB's summary (SUMMARIZE)", "Resumen de DuckDB (SUMMARIZE)"));
        let mut x = 2;
        let mut header = String::new();
        for (i, col) in scols.iter().enumerate() {
            if x + widths[i] > cols {
                break;
            }
            header += &format!("{:<w$} ", clip(&col.name, widths[i]), w = widths[i]);
            x += widths[i] + 1;
        }
        f += &format!("\x1b[{};2H{}{BOLD}{header}{RESET}", TOP, c.text);
        for (n, r) in srows.iter().enumerate().skip(*top).take(area) {
            let mut line = String::new();
            let mut x = 2;
            for (i, v) in r.iter().enumerate() {
                if x + widths[i] > cols {
                    break;
                }
                let t = clip(&fmt(v), widths[i]);
                line += &if scols[i].numeric { format!("{:>w$} ", t, w = widths[i]) } else { format!("{:<w$} ", t, w = widths[i]) };
                x += widths[i] + 1;
            }
            f += &format!("\x1b[{};2H{}{line}{RESET}", TOP + 1 + n - top, c.text);
        }
        f
    }

    fn grid(&mut self, cols: usize, area: usize) -> String {
        let c = &self.colors;
        let gutter = format!("{}", self.total.max(1)).len() + 1;
        // Keep the current column in view.
        if self.col < self.first_col {
            self.first_col = self.col;
        }
        let fits = |from: usize, to: usize, widths: &[usize]| gutter + 1 + widths[from..=to].iter().map(|w| w + 2).sum::<usize>() <= cols;
        while self.first_col < self.col && !fits(self.first_col, self.col, &self.widths) {
            self.first_col += 1;
        }
        let mut shown = Vec::new();
        let mut x = gutter + 2;
        for i in self.first_col..self.cols.len() {
            if x + self.widths[i] > cols && !shown.is_empty() {
                break;
            }
            shown.push(i);
            x += self.widths[i] + 2;
        }
        let mut f = String::new();
        let mut header = format!("{:>gutter$} ", "");
        let mut x = gutter + 2;
        self.header_spans.clear();
        for &i in &shown {
            let w = self.widths[i];
            let mark = match self.sort { Some((s, true)) if s == i => "▼", Some((s, false)) if s == i => "▲", _ => "" };
            let name = clip(&format!("{}{mark}", self.cols[i].name), w);
            let cell = if self.cols[i].numeric { format!("{name:>w$}") } else { format!("{name:<w$}") };
            header += &if i == self.col { format!("{}{}{BOLD}{cell}{RESET}  ", c.sel_bg, c.accent) } else { format!("{}{BOLD}{cell}{RESET}  ", c.text) };
            self.header_spans.push((x, x + w, i));
            x += w + 2;
        }
        f += &format!("\x1b[3;1H{header}");
        let types: String = shown.iter().map(|&i| {
            let w = self.widths[i];
            let t = clip(&self.cols[i].ty.to_lowercase(), w);
            if self.cols[i].numeric { format!("{t:>w$}  ") } else { format!("{t:<w$}  ") }
        }).collect();
        f += &format!("\x1b[4;{}H{}{types}{RESET}", gutter + 2, c.dim);
        for n in 0..area {
            let r = self.top + n;
            if r >= self.total {
                break;
            }
            let Some(values) = self.cache.get(r.wrapping_sub(self.cache_start)) else { break };
            let selected = r == self.row;
            let mut line = format!("{}{:>gutter$}{RESET} ", c.dim, r + 1);
            for &i in &shown {
                let w = self.widths[i];
                let t = clip(&fmt(&values[i]), w);
                let cell = if self.cols[i].numeric { format!("{t:>w$}") } else { format!("{t:<w$}") };
                let color = if matches!(values[i], Value::Null) { &c.dim } else if selected && i == self.col { &c.accent } else { &c.text };
                line += &format!("{color}{cell}{RESET}{}  ", if selected { c.sel_bg.as_str() } else { "" });
            }
            let y = TOP + 1 + n;
            if selected {
                f += &format!("\x1b[{y};1H{}\x1b[2K{line}{}\x1b[K{RESET}", c.sel_bg, c.sel_bg);
            } else {
                f += &format!("\x1b[{y};1H{line}");
            }
        }
        if self.total == 0 {
            f += &format!("\x1b[{};4H{}{}{RESET}", TOP + 2, c.muted, tr("No rows match.", "Ninguna fila coincide."));
        }
        f
    }

    fn summary(&mut self) {
        match summarize(&self.src) {
            Ok(rows) => {
                let first = rows.arr().first().cloned().unwrap_or(Value::obj());
                let names: Vec<String> = match &first { Value::Obj(items) => items.iter().map(|(k, _)| k.clone()).collect(), _ => Vec::new() };
                let scols: Vec<Col> = names.iter().map(|n| Col {
                    name: n.clone(), ty: String::new(),
                    numeric: ["approx_unique", "avg", "std", "q25", "q50", "q75", "count", "null_percentage"].contains(&n.as_str()),
                }).collect();
                let srows = rows.arr().iter().map(|r| names.iter().map(|n| r.get(n).clone()).collect()).collect();
                self.mode = Mode::Summary(scols, srows, 0);
            }
            Err(e) => self.status = self.why(e),
        }
    }
}

// --------------------------------------------------------------------------- shared with Mirador's table view

/// The WHERE clause for the filters (their SQL, all of them) and a search for a
/// text in every column; empty when there is neither.
pub(crate) fn where_sql<C: AsRef<str>>(conditions: &[(String, String)], search: &str, cols: &[C]) -> String {
    let mut parts: Vec<String> = conditions.iter().map(|(_, sql)| format!("({sql})")).collect();
    let q = search.trim();
    if !q.is_empty() {
        let pattern = format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        let any: Vec<String> = cols.iter()
            .map(|c| format!("CAST({} AS VARCHAR) ILIKE {} ESCAPE '\\'", sql_ident(c.as_ref()), sql_lit(&pattern))).collect();
        parts.push(format!("({})", any.join(" OR ")));
    }
    if parts.is_empty() { String::new() } else { format!(" WHERE {}", parts.join(" AND ")) }
}

/// ORDER BY one column, missing values last.
pub(crate) fn order_sql(name: &str, desc: bool) -> String {
    format!(" ORDER BY {} {} NULLS LAST", sql_ident(name), if desc { "DESC" } else { "ASC" })
}

/// Inf, -Inf or NaN, as R writes them (`n` isn't a finite number).
pub(crate) fn r_nonfinite(n: f64) -> &'static str {
    if n.is_nan() { "NaN" } else if n > 0.0 { "Inf" } else { "-Inf" }
}

/// Inf, -Inf or NaN as a DuckDB DOUBLE (`n` isn't a finite number).
fn sql_nonfinite(n: f64) -> &'static str {
    if n.is_nan() { "CAST('NaN' AS DOUBLE)" } else if n > 0.0 { "CAST('Infinity' AS DOUBLE)" } else { "CAST('-Infinity' AS DOUBLE)" }
}

/// A column type that can hold Inf, -Inf and NaN.
pub(crate) fn floating(ty: &str) -> bool {
    matches!(ty.to_uppercase().as_str(), "DOUBLE" | "FLOAT")
}

/// Values from DuckDB, with Inf, -Inf and NaN as R's text: JSON has no numbers for them
/// (Corral's writer makes them null, which would show as NA), so this is how Mirador's
/// page gets them, and shows them as they come.
pub(crate) fn nonfinite_as_text(v: Value) -> Value {
    match v {
        Value::Num(n) if !n.is_finite() => r_nonfinite(n).into(),
        Value::Arr(items) => Value::Arr(items.into_iter().map(nonfinite_as_text).collect()),
        Value::Obj(items) => Value::Obj(items.into_iter().map(|(k, v)| (k, nonfinite_as_text(v))).collect()),
        other => other,
    }
}

/// The other way, for a cell Mirador's page sends back (the `=` key): its "Inf", "-Inf"
/// or "NaN" from a column of type `ty` is that number again, not a text.
pub(crate) fn text_as_nonfinite(v: &Value, ty: &str) -> Value {
    let n = match v.str() {
        Some("Inf") => f64::INFINITY,
        Some("-Inf") => f64::NEG_INFINITY,
        Some("NaN") => f64::NAN,
        _ => return v.clone(),
    };
    if floating(ty) { Value::Num(n) } else { v.clone() }
}

/// SUMMARIZE's columns, in its order.
const SUMMARY: [&str; 12] = ["column_name", "column_type", "min", "max", "approx_unique", "avg", "std", "q25", "q50", "q75", "count", "null_percentage"];

/// DuckDB's summary of a table (SUMMARIZE), one row per column, with Inf, -Inf and NaN
/// written as R writes them (DuckDB gives these statistics as text: inf, -inf, nan, -nan).
/// DuckDB 1.5 stops the whole summary when a standard deviation isn't a finite number,
/// as in any column with Inf or NaN ("STDDEV_SAMP is out of range"), where DuckDB 2 says
/// NaN; then, and only for that error, the DOUBLE and FLOAT columns are summarized by
/// floating_summary.
pub(crate) fn summarize(src: &str) -> Result<Value, String> {
    let rows = match duck(&format!("SUMMARIZE SELECT * FROM {src}")) {
        Err(e) if e.contains("STDDEV_SAMP is out of range") => floating_summary(src).map_err(|_| e)?,
        other => other?,
    };
    Ok(summary_as_text(&rows))
}

/// SUMMARIZE's rows, with Inf, -Inf and NaN written as R writes them.
pub(crate) fn summary_as_text(rows: &Value) -> Value {
    Value::Arr(rows.arr().iter().map(|r| {
        let mut r = r.clone();
        if floating(r.get("column_type").str().unwrap_or("")) {
            for k in ["min", "max", "avg", "std", "q25", "q50", "q75"] {
                let r_text = match r.get(k).str() {
                    Some("inf") => "Inf",
                    Some("-inf") => "-Inf",
                    Some("nan" | "-nan") => "NaN",
                    _ => continue,
                };
                r.set(k, r_text.into());
            }
        }
        r
    }).collect())
}

/// SUMMARIZE for a table where it fails on DuckDB 1.5: the DOUBLE and FLOAT columns get
/// the same statistics from one query of their own, and SUMMARIZE does the others. The
/// standard deviation is DuckDB's own (stddev_samp, as SUMMARIZE's) for a column of finite
/// numbers, and NaN for one with Inf, -Inf or NaN, as DuckDB 2 and R's sd() say. A pass
/// before tells which columns those are, so that none of their values reaches stddev_samp,
/// where a 1e300 next to an Inf would still stop it.
fn floating_summary(src: &str) -> Result<Value, String> {
    let cols: Vec<(String, String)> = columns(src)?.arr().iter()
        .map(|c| (c.get("column_name").str().unwrap_or("").to_string(), c.get("column_type").str().unwrap_or("").to_string())).collect();
    let floats: Vec<&String> = cols.iter().filter(|(_, ty)| floating(ty)).map(|(name, _)| name).collect();
    if floats.is_empty() {
        return Err(String::new());
    }
    let others = if floats.len() < cols.len() {
        let skip: Vec<String> = floats.iter().map(|n| sql_ident(n)).collect();
        duck(&format!("SUMMARIZE SELECT * EXCLUDE ({}) FROM {src}", skip.join(", ")))?
    } else {
        Value::Arr(Vec::new())
    };
    let finite: Vec<String> = floats.iter().enumerate().map(|(k, n)| format!("bool_and(isfinite({})) AS finite{k}", sql_ident(n))).collect();
    let stats: Vec<String> = floats.iter().enumerate().map(|(k, n)| {
        let x = format!("t.{}", sql_ident(n));
        format!("min({x})::VARCHAR AS min{k}, max({x})::VARCHAR AS max{k}, approx_count_distinct({x}) AS approx_unique{k}, \
                 avg({x})::VARCHAR AS avg{k}, \
                 CASE WHEN bool_and(m.finite{k}) THEN stddev_samp({x}) FILTER (WHERE m.finite{k}) \
                      WHEN count({x}) > 1 THEN 'NaN'::DOUBLE END::VARCHAR AS std{k}, \
                 approx_quantile({x}, 0.25)::VARCHAR AS q25{k}, approx_quantile({x}, 0.5)::VARCHAR AS q50{k}, \
                 approx_quantile({x}, 0.75)::VARCHAR AS q75{k}, count(*) AS count{k}, \
                 CASE WHEN count(*) > 0 THEN (100.0 - count({x}) * 100.0 / count(*))::DECIMAL(9,2) END AS null_percentage{k}")
    }).collect();
    let sql = format!("SELECT {} FROM {src} AS t, (SELECT {} FROM {src}) AS m", stats.join(", "), finite.join(", "));
    let all = duck(&sql)?;
    let all = all.arr().first().cloned().unwrap_or(Value::Null);
    Ok(Value::Arr(cols.iter().filter_map(|(name, ty)| match floats.iter().position(|n| *n == name) {
        Some(k) => Some(Value::Obj(SUMMARY.iter().map(|&s| (s.to_string(), match s {
            "column_name" => name.as_str().into(),
            "column_type" => ty.as_str().into(),
            _ => all.get(&format!("{s}{k}")).clone(),
        })).collect())),
        None => others.arr().iter().find(|r| r.get("column_name").str() == Some(name)).cloned(),
    }).collect()))
}

/// What DuckDB said about a filter it rejected, as the viewer shows it.
pub(crate) fn invalid_filter(error: &str) -> String {
    let why = error.lines().next().unwrap_or(error);
    trf!("invalid filter: {why}", "filtro no válido: {why}")
}

/// The filter that keeps the rows whose column `name`, of DuckDB type `ty`, has the
/// value `cell` (the `=` key): what it shows (R style) and its SQL.
pub(crate) fn equal_condition(name: &str, ty: &str, cell: &Value) -> (String, String) {
    match cell {
        Value::Null => (format!("is.na({name})"), format!("{} IS NULL", sql_ident(name))),
        // R's NaN == NaN is NA, so R asks is.nan(); DuckDB's isnan() is the same.
        Value::Num(n) if n.is_nan() => (format!("is.nan({name})"), format!("isnan({})", sql_ident(name))),
        Value::Num(n) if n.is_infinite() => (format!("{name} == {}", fmt(cell)), format!("{} = {}", sql_ident(name), sql_nonfinite(*n))),
        Value::Num(n) => (format!("{name} == {}", fmt(cell)), format!("{} = {n}", sql_ident(name))),
        Value::Bool(b) => (format!("{name} == {}", fmt(cell)), format!("{} = {b}", sql_ident(name))),
        Value::Str(t) => (format!("{name} == \"{t}\""), format!("CAST({} AS VARCHAR) = {}", sql_ident(name), sql_lit(t))),
        // A list, a struct or a map: DuckDB reads Corral's JSON of it as a value of the
        // column's own type, and compares values. Texts don't compare: DuckDB writes
        // [1.5, 2.0] and {'a': 1.5}, Corral [1.5,2] and {"a":1.5}. Inf, -Inf and NaN go
        // as R's text, as Mirador's page has them (nonfinite_as_text) and sends them
        // back, so both give the same JSON; the cast reads them as numbers where the type
        // is DOUBLE or FLOAT, and leaves them as they are in a VARCHAR.
        Value::Arr(_) | Value::Obj(_) => {
            let json = nonfinite_as_text(cell.clone()).to_json();
            let value = format!("CAST(CAST({} AS JSON) AS {ty})", sql_lit(&json));
            // A map's entries in any order. DuckDB compares maps entry by entry, in order,
            // and a browser puts number-like keys first and in ascending order: Mirador's
            // page gets {"2":…,"1":…} and sends back {"1":…,"2":…}.
            let sql = if ty.starts_with("MAP(") {
                format!("list_sort(map_entries({})) = list_sort(map_entries({value}))", sql_ident(name))
            } else {
                format!("{} = {value}", sql_ident(name))
            };
            (format!("{name} == {json}"), sql)
        }
    }
}

/// A column name as a filter starts with it: as is, or in `backticks`.
pub(crate) fn filter_name(name: &str) -> String {
    if plain(name) { name.to_string() } else { format!("`{name}`") }
}

/// A plain SQL identifier (no quoting needed).
fn plain(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A filter written the R way or the SQL way, as DuckDB SQL: `&` `|` `!` `%in% c(...)`,
/// `is.na(x)`, `Inf`, `NaN`, `is.nan(x)`, `is.finite(x)`, `is.infinite(x)`, "text" in
/// double quotes; column names with dots (or `backticks`) get quoted.
pub(crate) fn translate<C: AsRef<str>>(expr: &str, cols: &[C]) -> String {
    let chars: Vec<char> = expr.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '.';
    while i < chars.len() {
        let c = chars[i];
        let rest: String = chars[i..].iter().collect();
        if c == '"' || c == '`' {
            // "text" is a value in R, unless it names a column; `name` is always a column.
            let end = chars[i + 1..].iter().position(|&x| x == c).map(|p| i + 1 + p).unwrap_or(chars.len());
            let inner: String = chars[i + 1..end.min(chars.len())].iter().collect();
            if c == '`' || cols.iter().any(|col| col.as_ref() == inner) {
                out += &sql_ident(&inner);
            } else {
                out += &sql_lit(&inner);
            }
            i = end + 1;
        } else if c == '\'' {
            let end = chars[i + 1..].iter().position(|&x| x == '\'').map(|p| i + 1 + p).unwrap_or(chars.len() - 1);
            out.extend(&chars[i..=end.min(chars.len() - 1)]);
            i = end + 1;
        } else if rest.starts_with("&&") || rest.starts_with("||") {
            out += if c == '&' { " AND " } else { " OR " };
            i += 2;
        } else if c == '&' || c == '|' {
            out += if c == '&' { " AND " } else { " OR " };
            i += 1;
        } else if c == '!' && chars.get(i + 1) != Some(&'=') {
            out += " NOT ";
            i += 1;
        } else if rest.starts_with("%in%") {
            out += " IN ";
            i += 4;
            while i < chars.len() && chars[i] == ' ' {
                i += 1;
            }
            if chars.get(i) == Some(&'c') && chars.get(i + 1) == Some(&'(') {
                i += 1; // c( -> (
            }
        } else if rest.starts_with("is.na(") {
            let close = chars[i + 6..].iter().position(|&x| x == ')').map(|p| i + 6 + p).unwrap_or(chars.len());
            let inner: String = chars[i + 6..close.min(chars.len())].iter().collect();
            out += &format!("({} IS NULL)", translate(&inner, cols).trim());
            i = close + 1;
        } else if is_word(c) && (i == 0 || !is_word(chars[i - 1])) {
            let end = chars[i..].iter().position(|&x| !is_word(x)).map(|p| i + p).unwrap_or(chars.len());
            let word: String = chars[i..end].iter().collect();
            let column = cols.iter().any(|col| col.as_ref() == word);
            match word.as_str() {
                w if column && !plain(w) => out += &sql_ident(w),
                "NA" | "NULL" => out += "NULL",
                "Inf" if !column => out += sql_nonfinite(f64::INFINITY),
                "NaN" if !column => out += sql_nonfinite(f64::NAN),
                "is.nan" => out += "isnan",
                "is.finite" => out += "isfinite",
                "is.infinite" => out += "isinf",
                _ => out += &word,
            }
            i = end;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out.replace("NOT  (", "NOT (")
        .replace("!= NULL", "IS NOT NULL")
        .replace("== NULL", "IS NULL")
        .replace("= NULL", "IS NULL")
}

pub(crate) fn count(sql: &str) -> Result<usize, String> {
    Ok(duck(sql)?.arr().first().and_then(|r| r.get("n").num()).unwrap_or(0.0) as usize)
}

/// The columns of `src`, each with its column_name and column_type. A SELECT over
/// DESCRIBE, not DESCRIBE alone: DuckDB 1.5.0 and 1.5.1 draw DESCRIBE as a box even
/// with -json, and the DuckDB on the PATH may be one of those (env::tool).
pub(crate) fn columns(src: &str) -> Result<Value, String> {
    duck(&format!("SELECT column_name, column_type FROM (DESCRIBE SELECT * FROM {src})"))
}

/// `corral _table --bench FILE [COLUMN]`: times the viewer's own steps on FILE,
/// without drawing, for bench/view.R: opening it (the first screen, DuckDB's start
/// included), a page from the middle, and every row sorted by COLUMN, descending.
/// Prints the seconds as JSON.
fn bench(path: &str, column: Option<&str>) -> Result<(), String> {
    let t = Instant::now();
    let mut v = Viewer::open(path, "bench")?;
    let first = t.elapsed().as_secs_f64();
    let t = Instant::now();
    v.fetch(v.total / 2)?;
    let middle = t.elapsed().as_secs_f64();
    let c = column.and_then(|n| v.cols.iter().position(|c| c.name == n)).unwrap_or(0);
    v.sort = Some((c, true));
    let t = Instant::now();
    v.fetch(0)?;
    let sort = t.elapsed().as_secs_f64();
    println!("{}", obj(vec![("first", first.into()), ("middle", middle.into()), ("sort", sort.into())]).to_json());
    Ok(())
}

pub fn run(args: &[String], _all: &[String]) -> Result<(), String> {
    if args.first().map(String::as_str) == Some("--bench") {
        let file = args.get(1).ok_or(tr("the file is missing", "falta el archivo"))?;
        return bench(file, args.get(2).map(String::as_str));
    }
    let file = args.first().cloned().or_else(|| std::env::var("CORRAL_FILE").ok()).ok_or(tr("the file is missing (an argument or CORRAL_FILE)", "falta el archivo (argumento o CORRAL_FILE)"))?;
    // Your own viewer, or VisiData if you prefer it (corral config table_viewer visidata).
    if let Ok(custom) = std::env::var("CORRAL_TABLE_VIEWER") {
        let argv: Vec<String> = custom.split_whitespace().map(|a| a.replace("{file}", &file)).collect();
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..]);
        if !custom.contains("{file}") {
            cmd.arg(&file);
        }
        return Err(format!("{}", cmd.exec()));
    }
    if env::config().get("table_viewer").str() == Some("visidata") && env::which("vd").is_some() {
        let err = Command::new("vd").arg("--config").arg(env::repo().join("lib/corral.visidatarc")).arg(&file).exec();
        return Err(err.to_string());
    }
    if !env::has_tool("duckdb") {
        message_screen(tr("DuckDB is missing", "Falta DuckDB"),
                       tr("The table viewer reads the file with DuckDB.\nInstall it, or use `corral config table_viewer visidata`.",
                          "El visor de tablas consulta el archivo con DuckDB.\nInstálalo o usa `corral config table_viewer visidata`."));
        return Ok(());
    }
    let title = std::env::var("CORRAL_TITLE").ok().filter(|t| !t.is_empty())
        .unwrap_or_else(|| file.rsplit('/').next().unwrap_or(&file).to_string());
    let mut v = match Viewer::open(&file, &title) {
        Ok(v) => v,
        Err(e) => {
            message_screen(tr("Couldn't open the table", "No pude abrir la tabla"), &e);
            return Ok(());
        }
    };
    let Some(scr) = Screen::enter(true) else { return Err(tr("not a terminal", "no hay una terminal").into()) };
    let mut size = scr.size();
    v.render(&scr);
    let mut spanish = crate::i18n::es();
    let mut dirty = false;
    loop {
        // Draw once the input that already arrived is handled: a burst of wheel
        // events or key repeat must not queue a redraw (and a query) for each one.
        if dirty && !scr.has_input() {
            v.render(&scr);
            dirty = false;
        }
        let key = scr.key(500);
        if scr.size() != size {
            size = scr.size();
            v.render(&scr);
        }
        let Some(key) = key else {
            // The language switched (corral config language): draw in the new one.
            if crate::i18n::es() != spanish {
                spanish = !spanish;
                v.render(&scr);
            }
            continue;
        };
        let (_, rows) = scr.size();
        let area = rows.saturating_sub(TOP + 1).max(1);
        v.status.clear();

        if v.typing.is_some() {
            match key.as_str() {
                "enter" => {
                    let (is_filter, text) = v.typing.take().unwrap_or_default();
                    if is_filter {
                        let text = text.trim().to_string();
                        if !text.is_empty() {
                            let sql = translate(&text, &v.cols);
                            v.add_condition(text, sql);
                        }
                    } else {
                        v.filter = text;
                        v.requery();
                    }
                }
                "esc" => v.typing = None,
                "backspace" => {
                    if let Some((_, q)) = v.typing.as_mut() {
                        q.pop();
                    }
                }
                k if k.chars().count() == 1 && !k.chars().next().unwrap().is_control() => {
                    if let Some((_, q)) = v.typing.as_mut() {
                        q.push_str(k);
                    }
                }
                _ => {}
            }
            dirty = true;
            continue;
        }

        match &mut v.mode {
            Mode::Row(_) | Mode::Summary(..) => {
                match key.as_str() {
                    "q" | "quit" => return Ok(()),
                    "esc" | "enter" | "i" | "left" | "h" => {
                        v.mode = Mode::Data;
                        v.top = v.row.saturating_sub(area / 2);
                    }
                    "down" | "j" => {
                        if let Mode::Summary(_, rows, top) = &mut v.mode { *top = (*top + 1).min(rows.len().saturating_sub(1)); } else { v.top += 1; }
                    }
                    "up" | "k" => {
                        if let Mode::Summary(_, _, top) = &mut v.mode { *top = top.saturating_sub(1); } else { v.top = v.top.saturating_sub(1); }
                    }
                    _ => {}
                }
                dirty = true;
                continue;
            }
            Mode::Data => {}
        }

        let last = v.total.saturating_sub(1);
        if let Some(rest) = key.strip_prefix("mouse:") {
            let nums: Vec<usize> = rest.split(':').filter_map(|x| x.parse().ok()).collect();
            if let [button, mx, my] = nums[..] {
                let last_col = v.cols.len().saturating_sub(1);
                match button {
                    64 => v.row = v.row.saturating_sub(3),
                    65 => v.row = (v.row + 3).min(last),
                    // Sideways: the horizontal wheel or a trackpad swipe (66, 67), or Shift + wheel (68, 69).
                    66 | 68 => v.col = v.col.saturating_sub(1),
                    67 | 69 => v.col = (v.col + 1).min(last_col),
                    0 if my == 3 => {
                        if let Some(&(_, _, i)) = v.header_spans.iter().find(|(a, b, _)| *a <= mx && mx < *b) {
                            v.col = i;
                            v.sort = match v.sort { Some((s, false)) if s == i => Some((i, true)), Some((s, true)) if s == i => None, _ => Some((i, false)) };
                            v.requery();
                        }
                    }
                    0 if my > TOP => {
                        let r = v.top + my - TOP - 1;
                        if r < v.total {
                            v.row = r;
                        }
                        if let Some(&(_, _, i)) = v.header_spans.iter().find(|(a, b, _)| *a <= mx && mx < *b) {
                            v.col = i;
                        }
                    }
                    _ => {}
                }
            }
            dirty = true;
            continue;
        }
        match key.as_str() {
            "q" | "quit" | "esc" => return Ok(()),
            "down" | "j" => v.row = (v.row + 1).min(last),
            "up" | "k" => v.row = v.row.saturating_sub(1),
            "pgdn" | " " => v.row = (v.row + area).min(last),
            "pgup" => v.row = v.row.saturating_sub(area),
            "home" | "g" => v.row = 0,
            "end" | "G" => v.row = last,
            "right" | "l" => v.col = (v.col + 1).min(v.cols.len().saturating_sub(1)),
            "left" | "h" => v.col = v.col.saturating_sub(1),
            "0" => v.col = 0,
            "$" => v.col = v.cols.len().saturating_sub(1),
            "s" => {
                let i = v.col;
                v.sort = match v.sort { Some((s, false)) if s == i => Some((i, true)), Some((s, true)) if s == i => None, _ => Some((i, false)) };
                v.requery();
            }
            "/" => v.typing = Some((false, String::new())), // an empty search clears it
            "f" => {
                // Start from the current column's name.
                v.typing = Some((true, format!("{} ", filter_name(&v.cols[v.col].name))));
            }
            "=" if v.total > 0 => {
                // Keep the rows with the value of the selected cell.
                v.ensure(v.row, 1);
                let cell = v.cache.get(v.row.wrapping_sub(v.cache_start)).map(|r| r[v.col].clone()).unwrap_or(Value::Null);
                let (label, sql) = equal_condition(&v.cols[v.col].name, &v.cols[v.col].ty, &cell);
                v.add_condition(label, sql);
            }
            "x" => {
                v.conditions.clear();
                v.filter.clear();
                v.requery();
            }
            "enter" if v.total > 0 => {
                v.mode = Mode::Row(v.row);
                v.top = 0;
            }
            "i" => v.summary(),
            "m" => {
                // The same file in Mirador, in the browser; this viewer stays open.
                let path = std::fs::canonicalize(&file).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| file.clone());
                let session = std::env::var("CORRAL_SESSION").ok();
                v.status = tr("opening in Mirador…", "abriendo en Mirador…").into();
                v.render(&scr);
                v.status = match crate::plots::table_to_mirador(&path, &title, session.as_deref()) {
                    Ok(()) => tr("open in Mirador, in the browser · q closes this viewer", "abierta en Mirador, en el navegador · q cierra este visor").into(),
                    Err(e) => format!("Mirador: {e}"),
                };
            }
            _ => {}
        }
        dirty = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cols() -> Vec<Col> {
        ["mpg", "cyl", "region", "activo", "Sepal.Length", "x"].iter()
            .map(|n| Col { name: n.to_string(), ty: String::new(), numeric: false }).collect()
    }

    fn sql(e: &str) -> String {
        translate(e, &cols()).split_whitespace().collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn r_style_filters() {
        assert_eq!(sql("mpg > 20 & cyl == 6"), "mpg > 20 AND cyl == 6");
        assert_eq!(sql("cyl == 4 | cyl == 8"), "cyl == 4 OR cyl == 8");
        assert_eq!(sql("region %in% c(\"a\", \"b\")"), "region IN ('a', 'b')");
        assert_eq!(sql("is.na(x)"), "(x IS NULL)");
        assert_eq!(sql("!is.na(x)"), "NOT (x IS NULL)");
        assert_eq!(sql("!activo"), "NOT activo");
        assert_eq!(sql("Sepal.Length > 5"), "\"Sepal.Length\" > 5");
        assert_eq!(sql("region == \"norte\""), "region == 'norte'");
        assert_eq!(sql("`Sepal.Length` >= 5.5"), "\"Sepal.Length\" >= 5.5");
        assert_eq!(sql("x != NA"), "x IS NOT NULL");
        assert_eq!(sql("x == NA"), "x IS NULL");
    }

    #[test]
    fn equal_to_the_cell() {
        assert_eq!(equal_condition("region", "VARCHAR", &Value::Str("North".into())),
                   ("region == \"North\"".into(), "CAST(\"region\" AS VARCHAR) = 'North'".into()));
        assert_eq!(equal_condition("mpg", "DOUBLE", &Value::Num(21.0)).0, "mpg == 21");
        assert_eq!(equal_condition("x", "DOUBLE", &Value::Null), ("is.na(x)".into(), "\"x\" IS NULL".into()));
        assert_eq!(filter_name("Sepal.Length"), "`Sepal.Length`");
        assert_eq!(filter_name("mpg"), "mpg");
        let names = ["mpg".to_string(), "cyl".to_string()];
        assert_eq!(where_sql(&[("mpg > 20".into(), "mpg > 20".into())], "", &names), " WHERE (mpg > 20)");
        assert_eq!(translate("mpg > 20 & cyl == 6", &names), "mpg > 20  AND  cyl == 6");
    }

    #[test]
    fn inf_and_nan_in_filters() {
        assert_eq!(sql("x == Inf"), "x == CAST('Infinity' AS DOUBLE)");
        assert_eq!(sql("x > -Inf & !is.nan(x)"), "x > -CAST('Infinity' AS DOUBLE) AND NOT isnan(x)");
        assert_eq!(sql("is.finite(mpg) | is.infinite(cyl)"), "isfinite(mpg) OR isinf(cyl)");
        assert_eq!(sql("x == NaN"), "x == CAST('NaN' AS DOUBLE)");
        // A column named Inf is that column.
        let named = ["Inf".to_string(), "x".to_string()];
        assert_eq!(translate("Inf > 0", &named), "Inf > 0");
        assert_eq!(equal_condition("x", "DOUBLE", &Value::Num(f64::INFINITY)), ("x == Inf".into(), "\"x\" = CAST('Infinity' AS DOUBLE)".into()));
        assert_eq!(equal_condition("x", "DOUBLE", &Value::Num(f64::NEG_INFINITY)).0, "x == -Inf");
        assert_eq!(equal_condition("x", "DOUBLE", &Value::Num(f64::NAN)), ("is.nan(x)".into(), "isnan(\"x\")".into()));
        assert_eq!(fmt(&Value::Arr(vec![1.5.into(), f64::INFINITY.into(), Value::Null])), "[1.5,\"Inf\",null]");
    }

    /// `=` on a list or a struct: DuckDB reads the cell's JSON as a value of the column's
    /// type. Its own text of the cell, [1.5, 2.0] and {'a': 1.5}, isn't that JSON.
    #[test]
    fn equal_to_a_list_or_a_struct() {
        let list = Value::Arr(vec![1.5.into(), 2.0.into()]);
        assert_eq!(equal_condition("l", "DOUBLE[]", &list),
                   ("l == [1.5,2]".into(), "\"l\" = CAST(CAST('[1.5,2]' AS JSON) AS DOUBLE[])".into()));
        let s = obj(vec![("a", 1.5.into()), ("b", "it's".into())]);
        assert_eq!(equal_condition("s", "STRUCT(a DOUBLE, b VARCHAR)", &s),
                   (r#"s == {"a":1.5,"b":"it's"}"#.into(), r#""s" = CAST(CAST('{"a":1.5,"b":"it''s"}' AS JSON) AS STRUCT(a DOUBLE, b VARCHAR))"#.into()));
        // Inf, -Inf and NaN as R's text, whether the viewer's numbers or the text Mirador's
        // page got and sends back.
        let want: (String, String) = (r#"li == [1.5,"Inf","NaN","-Inf",null]"#.into(),
                                      r#""li" = CAST(CAST('[1.5,"Inf","NaN","-Inf",null]' AS JSON) AS DOUBLE[])"#.into());
        let numbers = Value::Arr(vec![1.5.into(), f64::INFINITY.into(), f64::NAN.into(), f64::NEG_INFINITY.into(), Value::Null]);
        assert_eq!(equal_condition("li", "DOUBLE[]", &numbers), want);
        let page = Value::Arr(vec![1.5.into(), "Inf".into(), "NaN".into(), "-Inf".into(), Value::Null]);
        assert_eq!(equal_condition("li", "DOUBLE[]", &text_as_nonfinite(&page, "DOUBLE[]")), want);
        // A map's entries in any order, as a browser may send them back.
        let m = obj(vec![("2", "b".into()), ("1", "a".into())]);
        assert_eq!(equal_condition("m", "MAP(INTEGER, VARCHAR)", &m).1,
                   r#"list_sort(map_entries("m")) = list_sort(map_entries(CAST(CAST('{"2":"b","1":"a"}' AS JSON) AS MAP(INTEGER, VARCHAR))))"#);
    }

    /// The viewer's own queries (bench's path, and the summary) on a file with NA, Inf,
    /// -Inf and NaN, which the DuckDB CLI writes in -json as bare Infinity, -Infinity and
    /// NaN; and what Mirador's page gets from the same rows. Needs the duckdb CLI; without
    /// it, there is nothing to check.
    #[test]
    fn a_table_with_inf_and_nan() {
        if !env::has_tool("duckdb") {
            return;
        }
        let _one = crate::duckdb::TESTS.lock().unwrap_or_else(|e| e.into_inner());
        // DuckDB 1.4 writes NaN as null (and Inf as 1e999, which reads as Inf): its NaN
        // can't be told from NA, so there is nothing of this to check with it.
        if duck("SELECT 'nan'::DOUBLE AS x").unwrap().arr()[0].get("x").is_null() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("corral-test-nonfinite-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("t.parquet");
        let path = file.to_str().unwrap();
        // R's data.frame(dbl = c(1.5, NA, Inf, -Inf, NaN, 1e300)), with the same in a FLOAT
        // and a text column whose largest value is the text "inf".
        duck(&format!("COPY (SELECT i, dbl::DOUBLE AS dbl, flt::FLOAT AS flt, s FROM (VALUES \
                       (1, '1.5', '1.5', 'a'), (2, NULL, NULL, 'inf'), (3, 'inf', 'inf', 'b'), (4, '-inf', '-inf', 'c'), \
                       (5, 'nan', 'nan', 'd'), (6, '1e300', '2.5', 'e')) t(i, dbl, flt, s)) TO {}", sql_lit(path))).unwrap();

        let mut v = Viewer::open(path, "t").unwrap();
        assert_eq!((v.all, v.total), (6, 6));
        let at = |v: &Viewer, name: &str| v.cols.iter().position(|c| c.name == name).unwrap();
        let shown = |v: &Viewer, name: &str| -> Vec<String> { v.cache.iter().map(|r| fmt(&r[at(v, name)])).collect() };
        assert_eq!(shown(&v, "dbl"), ["1.5", "NA", "Inf", "-Inf", "NaN", "1.0000e300"]);
        assert_eq!(shown(&v, "flt"), ["1.5", "NA", "Inf", "-Inf", "NaN", "2.5"]);
        assert_eq!(shown(&v, "s"), ["a", "inf", "b", "c", "d", "e"]);
        let row = v.row_view(2, 200, 20);
        assert!(row.contains("Inf") && !row.contains("inf"), "{row:?}");
        assert!(v.row_view(4, 200, 20).contains("NaN"));

        // Sorted by DuckDB: NaN above every number, NA last either way.
        let (dbl, mut order) = (at(&v, "dbl"), Vec::new());
        for desc in [false, true] {
            v.sort = Some((dbl, desc));
            v.fetch(0).unwrap();
            order.push(shown(&v, "i"));
        }
        assert_eq!(order, [["4", "1", "6", "3", "5", "2"], ["5", "3", "6", "1", "4", "2"]]);

        // Filters: `=` on every cell keeps its one row, and the same written by hand.
        v.sort = None;
        v.fetch(0).unwrap();
        let n = |conditions: &[(String, String)], search: &str| count(&format!("SELECT count(*) AS n FROM {}{}", v.src, where_sql(conditions, search, &v.cols))).unwrap();
        for name in ["dbl", "flt"] {
            for r in 0..6 {
                let cond = equal_condition(name, &v.cols[at(&v, name)].ty, &v.cache[r][at(&v, name)]);
                assert_eq!(n(std::slice::from_ref(&cond), ""), 1, "{cond:?}");
            }
        }
        for (filter, rows) in [("dbl == Inf", 1), ("dbl == -Inf", 1), ("is.nan(dbl)", 1), ("is.infinite(flt)", 2), ("is.finite(dbl)", 2),
                               ("dbl < 0", 1), ("!is.na(flt) & !is.finite(flt)", 3), ("s == \"inf\"", 1)] {
            assert_eq!(n(&[(filter.into(), translate(filter, &v.cols))], ""), rows, "{filter}");
        }
        // The search reads DuckDB's text, inf and nan, as the text column's own "inf".
        assert_eq!((n(&[], "Inf"), n(&[], "NaN")), (3, 1));

        // Mirador's page gets them as R's text, in JSON a browser reads, and its `=` gives
        // them back as numbers for the DOUBLE and FLOAT columns only.
        let page = nonfinite_as_text(duck(&format!("SELECT * FROM {}", v.src)).unwrap()).to_json();
        assert!(page.contains(r#"{"i":3,"dbl":"Inf","flt":"Inf","s":"b"}"#) && page.contains(r#""dbl":"-Inf""#) && page.contains(r#""dbl":"NaN""#), "{page}");
        let back = crate::json::parse(&page).unwrap();
        for (r, name, ty) in [(2, "dbl", "DOUBLE"), (3, "flt", "FLOAT"), (4, "dbl", "DOUBLE"), (1, "s", "VARCHAR")] {
            let cell = text_as_nonfinite(back.arr()[r].get(name), ty);
            assert_eq!(n(&[equal_condition(name, ty, &cell)], ""), 1, "{name} {cell:?}");
        }
        assert_eq!(text_as_nonfinite(&"Inf".into(), "VARCHAR"), Value::from("Inf"));

        // The summary, SUMMARIZE's or floating_summary's on DuckDB 1.5: R's spelling in the
        // DOUBLE and FLOAT columns, the text column's "inf" as it is.
        let sum = summarize(&v.src).unwrap();
        let get = |name: &str, k: &str| sum.arr().iter().find(|r| r.get("column_name").str() == Some(name)).unwrap().get(k).clone();
        assert_eq!(sum.arr().iter().map(|r| r.get("column_name").str().unwrap()).collect::<Vec<_>>(), ["i", "dbl", "flt", "s"]);
        for name in ["dbl", "flt"] {
            for (k, want) in [("min", "-Inf"), ("max", "NaN"), ("avg", "NaN"), ("std", "NaN"), ("null_percentage", "16.67")] {
                assert_eq!(get(name, k).str(), Some(want), "{name} {k}");
            }
            assert_eq!(get(name, "count").num(), Some(6.0));
        }
        assert_eq!((get("s", "max").str(), get("i", "avg").str()), (Some("inf"), Some("3.5")));
        v.summary();
        assert!(v.status.is_empty() && matches!(v.mode, Mode::Summary(..)), "{}", v.status);

        // floating_summary gives what SUMMARIZE gives, field by field and in its order, on a
        // table both can summarize: its standard deviation is stddev_samp's too, so a column
        // of 100,000 times 1e16, whose mean avg() rounds, still has none (it had 26,848).
        let file = dir.join("clean.parquet");
        duck(&format!("COPY (SELECT range AS i, range::DOUBLE * 1.37 AS d, (range * 0.5)::FLOAT AS f, CASE WHEN range % 3 > 0 THEN range / 7 END AS dn, \
                       1e16::DOUBLE AS same, 'x' || range AS s FROM range(100000)) TO {}", sql_lit(file.to_str().unwrap()))).unwrap();
        let src = table_source(file.to_str().unwrap());
        let (theirs, ours) = (duck(&format!("SUMMARIZE SELECT * FROM {src}")).unwrap(), floating_summary(&src).unwrap());
        assert_eq!(theirs, ours);
        let keys = |r: &Value| match r { Value::Obj(items) => items.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>(), _ => Vec::new() };
        assert!(ours.arr().iter().all(|r| keys(r) == SUMMARY), "{}", ours.to_json());
        let same = ours.arr().iter().find(|r| r.get("column_name").str() == Some("same")).unwrap();
        assert_eq!(same.get("std").str(), Some("0.0"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `=` on a list, a struct, a list with Inf, -Inf, NaN and NA, a map, and a list of
    /// text with "Inf" in it keeps exactly the selected row, in the viewer and from what
    /// Mirador's page sends back. It kept none: DuckDB's text of the cell was compared with
    /// Corral's JSON of it. Needs the duckdb CLI; without it, there is nothing to check.
    #[test]
    fn equal_on_a_list_or_a_struct() {
        if !env::has_tool("duckdb") {
            return;
        }
        let _one = crate::duckdb::TESTS.lock().unwrap_or_else(|e| e.into_inner());
        // DuckDB 1.4 writes NaN as null, in a list too, and a list or a struct as its own
        // text ("[1.5, 2.0]"), which `=` compares as text: no NaN of it, nor these labels.
        let v14 = duck("SELECT 'nan'::DOUBLE AS x").unwrap().arr()[0].get("x").is_null();
        let dir = std::env::temp_dir().join(format!("corral-test-nested-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("t.parquet");
        let path = file.to_str().unwrap();
        duck(&format!("COPY (SELECT i, l::DOUBLE[] AS l, s::STRUCT(a DOUBLE, b VARCHAR) AS s, li::DOUBLE[] AS li, m::MAP(VARCHAR, INTEGER) AS m, lv FROM (VALUES \
                       (1, [1.5, 2], {{'a': 1.5, 'b': 'x'}}, ['1.5', 'inf', 'nan', '-inf'], MAP {{'k': 1}}, ['Inf']), \
                       (2, [1.5, 3], {{'a': 2.5, 'b': 'x'}}, ['1.5', 'inf'], MAP {{'k': 1, 'j': 2}}, ['it''s', 'Inf']), \
                       (3, [], {{'a': NULL, 'b': 'y'}}, ['nan', NULL], MAP {{}}, [])) t(i, l, s, li, m, lv)) TO {}", sql_lit(path))).unwrap();

        let mut v = Viewer::open(path, "t").unwrap();
        let at = |v: &Viewer, name: &str| v.cols.iter().position(|c| c.name == name).unwrap();
        let cells: Vec<Vec<Value>> = v.cache.clone();
        let page = crate::json::parse(&nonfinite_as_text(duck(&format!("SELECT * FROM {}", v.src)).unwrap()).to_json()).unwrap();
        let names: &[&str] = if v14 { &["l", "s", "m", "lv"] } else { &["l", "s", "li", "m", "lv"] };
        for &name in names {
            let c = at(&v, name);
            let ty = v.cols[c].ty.clone();
            for r in 0..3 {
                // The viewer: its cell, its filter, and the one row it keeps.
                let (label, sql) = equal_condition(name, &ty, &cells[r][c]);
                v.add_condition(label.clone(), sql);
                assert!(v.status.is_empty(), "{label}: {}", v.status);
                assert_eq!(v.total, 1, "{label}");
                assert_eq!(v.cache[0][at(&v, "i")].num(), Some(r as f64 + 1.0), "{label}");
                v.conditions.clear();
                v.requery();
                // Mirador: the cell its page got, sent back, gives the same filter.
                let back = equal_condition(name, &ty, &text_as_nonfinite(page.arr()[r].get(name), &ty));
                assert_eq!(back.0, label);
                assert_eq!(count(&format!("SELECT count(*) AS n FROM {}{}", v.src, where_sql(&[back], "", &v.cols))).unwrap(), 1, "{label}");
            }
        }
        // A map with its entries in another order, as a browser sends back number-like keys,
        // is the same map.
        let reordered = equal_condition("m", &v.cols[at(&v, "m")].ty, &obj(vec![("j", 2.0.into()), ("k", 1.0.into())]));
        assert_eq!(count(&format!("SELECT count(*) AS n FROM {}{}", v.src, where_sql(&[reordered], "", &v.cols))).unwrap(), 1);
        let label = |name: &str, r: usize| equal_condition(name, &v.cols[at(&v, name)].ty, &cells[r][at(&v, name)]).0;
        if !v14 {
            assert_eq!(label("l", 0), "l == [1.5,2]");
            assert_eq!(label("s", 2), r#"s == {"a":null,"b":"y"}"#);
            assert_eq!(label("m", 1), r#"m == {"k":1,"j":2}"#);
            assert_eq!(label("lv", 0), r#"lv == ["Inf"]"#);
            assert_eq!(label("li", 0), r#"li == [1.5,"Inf","NaN","-Inf"]"#);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Text in a table can't write to the terminal: escape sequences in a cell and in a
    /// column name show with spaces where their control characters were. The viewer's own
    /// screens need the duckdb CLI; without it, only clip is checked.
    #[test]
    fn control_characters_in_a_table_dont_reach_the_terminal() {
        assert_eq!(clip("a\x1b[2Jb\x07c\u{9b}d\n", 20), "a [2Jb c d ");
        assert_eq!(clip("a\x1b[2Jbcdef", 5), "a [2…");
        if !env::has_tool("duckdb") {
            return;
        }
        let _one = crate::duckdb::TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("corral-test-controls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("t.parquet");
        let path = file.to_str().unwrap();
        // A cell that would set the terminal's title and clear it, under a name that turns it red.
        duck(&format!("COPY (SELECT 'x' || chr(27) || ']0;owned' || chr(7) || chr(27) || '[2J' AS {}) TO {}",
                      sql_ident("n\x1b[31m"), sql_lit(path))).unwrap();
        let mut v = Viewer::open(path, "t").unwrap();
        let mut screens = vec![v.grid(200, 20), v.row_view(0, 200, 20)];
        v.summary();
        screens.push(v.summary_view(200, 20));
        for s in &screens {
            assert!(s.contains("x ]0;owned  [2J") && s.contains("n [31m"), "{s:?}");
            assert!(!s.contains('\x07') && !s.contains("\x1b]") && !s.contains("\x1b[2J") && !s.contains("\x1b[31m"), "{s:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sql_filters_pass_through() {
        assert_eq!(sql("region LIKE 'nor%' AND mpg BETWEEN 10 AND 20"), "region LIKE 'nor%' AND mpg BETWEEN 10 AND 20");
        assert_eq!(sql("x = NULL"), "x IS NULL");
    }
}
