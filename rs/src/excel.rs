//! A sheet of an Excel workbook (.xlsx, .xlsm) as a table the viewer and Mirador open.
//!
//! The workbook is a zip of XML that Corral reads by itself (crate::zip), so nothing is
//! downloaded: DuckDB's own extension for it weighs 15 MB, doesn't say which sheets there
//! are, and gives no rows for a sheet with a title over its table. The sheet becomes a
//! Parquet file in Corral's private folder, which the viewer reads as any other table.
//!
//! What it takes as the table: the header is the first row filled in more than half of what
//! the sheet's rows usually are, so a title or a note over the table stays out (and how many
//! rows did is told); a column has a type when all its cells share it, and is text
//! otherwise; an error (#N/A) is a missing value.
//!
//! A workbook comes from anyone: what it unzips to, its columns and its table have a limit.

use crate::env;
use crate::i18n::tr;
use crate::mirador::{duck, sql_ident, sql_lit};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The most a workbook, or a part of it once unzipped, may weigh: it is read whole.
const MOST: usize = 1 << 30;
/// The sheets kept as tables: the newest ones, for a day.
const KEPT: usize = 20;
const KEPT_FOR: Duration = Duration::from_secs(24 * 3600);
/// The most columns Excel has, and the most cells a table of Corral's takes from it.
const COLUMNS: usize = 16_384;
const CELLS: usize = 200_000_000;
/// The rows looked at to find the header.
const LOOKED_AT: usize = 50;

pub(crate) fn is_book(path: &Path) -> bool {
    path.extension().is_some_and(|e| ["xlsx", "xlsm"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

// --------------------------------------------------------------------------- the XML

enum Event<'a> {
    /// A tag's name without its prefix, its attributes, and whether it closes itself.
    Open(&'a str, &'a str, bool),
    Close(&'a str),
    Text(&'a str),
}

/// What Excel's XML has, one piece at a time: tags and text. Comments and declarations are
/// passed over.
struct Xml<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> Iterator for Xml<'a> {
    type Item = Event<'a>;

    fn next(&mut self) -> Option<Event<'a>> {
        loop {
            let rest = &self.text[self.at..];
            if rest.is_empty() {
                return None;
            }
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                self.at += end;
                return Some(Event::Text(&rest[..end]));
            }
            if rest.starts_with("<!") || rest.starts_with("<?") {
                let (open, close) = if rest.starts_with("<!--") { (4, "-->") } else if rest.starts_with("<![CDATA[") { (9, "]]>") } else { (2, ">") };
                let end = rest[open..].find(close).map_or(rest.len(), |e| open + e);
                self.at += (end + close.len()).min(rest.len());
                if open == 9 {
                    return Some(Event::Text(&rest[open..end]));
                }
                continue;
            }
            // The > that ends the tag isn't one inside an attribute.
            let (mut quote, mut end) = (0u8, rest.len());
            for (i, b) in rest.bytes().enumerate().skip(1) {
                match b {
                    b'"' | b'\'' if quote == 0 => quote = b,
                    _ if quote != 0 && b == quote => quote = 0,
                    b'>' if quote == 0 => {
                        end = i;
                        break;
                    }
                    _ => {}
                }
            }
            self.at += (end + 1).min(rest.len());
            let tag = &rest[1..end];
            let local = |n: &'a str| n.rsplit(':').next().unwrap_or(n);
            if let Some(name) = tag.strip_prefix('/') {
                return Some(Event::Close(local(name.trim())));
            }
            let (tag, alone) = tag.strip_suffix('/').map_or((tag, false), |t| (t, true));
            let (name, attrs) = tag.split_once(|c: char| c.is_whitespace()).unwrap_or((tag, ""));
            return Some(Event::Open(local(name), attrs, alone));
        }
    }
}

fn xml(text: &str) -> Xml<'_> {
    Xml { text, at: 0 }
}

/// An attribute's value, by its whole name (`r` isn't `r:id`).
fn attr<'a>(attrs: &'a str, name: &str) -> Option<Cow<'a, str>> {
    let mut rest = attrs;
    loop {
        let (key, after) = rest.split_once('=')?;
        let after = after.trim_start();
        let quote = after.chars().next().filter(|q| matches!(q, '"' | '\''))?;
        let (value, left) = after[1..].split_once(quote)?;
        if key.trim() == name {
            return Some(plain(value));
        }
        rest = left;
    }
}

/// Text without XML's entities, nor Excel's own for characters XML can't have (_x000D_).
fn plain(text: &str) -> Cow<'_, str> {
    if !text.contains('&') && !text.contains("_x") {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(i) = rest.find(['&', '_']) {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let hex = |s: &str| u32::from_str_radix(s, 16).ok().and_then(char::from_u32);
        let (found, len) = if rest.starts_with('&') {
            let end = rest.bytes().take(12).position(|b| b == b';').unwrap_or(0);
            let c = match rest.get(1..end.max(1)).unwrap_or("") {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                n => n.strip_prefix("#x").and_then(hex).or_else(|| n.strip_prefix('#').and_then(|d| d.parse().ok()).and_then(char::from_u32)),
            };
            (c, end + 1)
        } else {
            (rest.get(..7).filter(|s| s.starts_with("_x") && s.ends_with('_')).and_then(|s| hex(&s[2..6])), 7)
        };
        match found {
            Some(c) => {
                // Nothing after it takes a NUL: DuckDB's CLI ends the line there.
                out.push(if c == '\0' { '\u{fffd}' } else { c });
                rest = &rest[len..];
            }
            None => {
                out.push_str(&rest[..1]);
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    Cow::Owned(out)
}

// --------------------------------------------------------------------------- the workbook

/// How a number is shown, by its cell's format.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Shown {
    Number,
    Date,
    Time,
    DateTime,
}

#[derive(Clone, PartialEq, Debug)]
enum Cell {
    Empty,
    Num(f64),
    Bool(bool),
    /// 2024-02-29, 2024-02-29 10:30:00 or 10:30:00.
    When(Shown, String),
    Text(String),
}

struct Book {
    zip: Vec<u8>,
    /// Each sheet you can see in Excel: its name and its part of the zip.
    sheets: Vec<(String, String)>,
    strings: Vec<String>,
    styles: Vec<Shown>,
    /// Dates count from 1904 (an old Excel for Mac).
    from_1904: bool,
}

fn text_of(mut bytes: Vec<u8>) -> String {
    bytes.iter_mut().filter(|b| **b == 0).for_each(|b| *b = b' ');
    String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

impl Book {
    fn open(path: &Path) -> Result<Book, String> {
        let bad = |e: String| trf!("{}: {e}", "{}: {e}", path.display());
        let len = std::fs::metadata(path).map_err(|e| bad(e.to_string()))?.len();
        if len > MOST as u64 {
            return Err(bad(tr("too large to read as a workbook (1 GB at most)", "demasiado grande para leerlo como libro (1 GB como máximo)").into()));
        }
        let zip = std::fs::read(path).map_err(|e| bad(e.to_string()))?;
        if !zip.starts_with(b"PK") && !zip.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]) {
            return Err(bad(tr("not an Excel workbook", "no es un libro de Excel").into()));
        }
        if zip.starts_with(&[0xd0, 0xcf, 0x11, 0xe0]) {
            return Err(bad(tr("it has a password, or it is an old .xls: save it as .xlsx without one", "tiene contraseña o es un .xls antiguo: guárdalo como .xlsx sin ella").into()));
        }
        let part = |name: &str| -> Result<Option<String>, String> {
            Ok(crate::zip::member(&zip, name, MOST).map_err(bad)?.map(text_of))
        };
        let targets = |rels: &str, base: &str| -> HashMap<String, (String, String)> {
            xml(rels).filter_map(|e| match e {
                Event::Open("Relationship", a, _) => {
                    let target = attr(a, "Target")?;
                    let whole = target.strip_prefix('/').map_or_else(|| format!("{base}{target}"), String::from);
                    Some((attr(a, "Id")?.into_owned(), (attr(a, "Type")?.into_owned(), whole)))
                }
                _ => None,
            }).collect()
        };
        let main = part("_rels/.rels")?.and_then(|r| targets(&r, "").into_values().find(|(t, _)| t.ends_with("/officeDocument")))
            .map_or_else(|| "xl/workbook.xml".to_string(), |(_, p)| p);
        let workbook = part(&main)?.ok_or_else(|| bad(tr("not an Excel workbook", "no es un libro de Excel").into()))?;
        let (base, file) = main.rsplit_once('/').map_or((String::new(), main.as_str()), |(b, f)| (format!("{b}/"), f));
        let rels = targets(&part(&format!("{base}_rels/{file}.rels"))?.unwrap_or_default(), &base);
        let of_type = |ty: &str| rels.values().find(|(t, _)| t.ends_with(ty)).map(|(_, p)| p.clone());
        let (mut sheets, mut from_1904) = (Vec::new(), false);
        for e in xml(&workbook) {
            match e {
                Event::Open("workbookPr", a, _) => from_1904 = attr(a, "date1904").is_some_and(|v| v == "1" || v == "true"),
                // A chart has a sheet of its own, with no cells.
                Event::Open("sheet", a, _) if attr(a, "state").is_none_or(|s| s == "visible") => {
                    let id = a.split_whitespace().find_map(|w| w.split_once('=').filter(|(k, _)| k.ends_with(":id")).map(|(k, _)| k)).and_then(|k| attr(a, k));
                    if let (Some(name), Some((ty, p))) = (attr(a, "name"), id.and_then(|i| rels.get(i.as_ref()))) {
                        if ty.ends_with("/worksheet") {
                            sheets.push((name.into_owned(), p.clone()));
                        }
                    }
                }
                _ => {}
            }
        }
        let strings = of_type("/sharedStrings").map(|p| part(&p)).transpose()?.flatten().map(|t| shared_strings(&t)).unwrap_or_default();
        let styles = of_type("/styles").map(|p| part(&p)).transpose()?.flatten().map(|t| styles(&t)).unwrap_or_default();
        Ok(Book { sheets, strings, styles, from_1904, zip })
    }

    fn sheet(&self, part: &str) -> Result<String, String> {
        let bytes = crate::zip::member(&self.zip, part, MOST)?.ok_or(tr("the sheet isn't in the workbook", "la hoja no está en el libro"))?;
        Ok(text_of(bytes))
    }

    /// Each row of a sheet that has something, in order: its cells, by their column.
    /// `row` returns whether to go on.
    fn rows(&self, sheet: &str, mut row: impl FnMut(&[(usize, Cell)]) -> bool) {
        let mut cells: Vec<(usize, Cell)> = Vec::new();
        // The cell being read: its column, its type, how its number is shown, its value.
        let (mut col, mut kind, mut shown, mut value) = (0usize, Cow::Borrowed("n"), Shown::Number, String::new());
        let (mut next, mut taking, mut phonetic) = (0usize, false, false);
        for e in xml(sheet) {
            match e {
                Event::Open("row", ..) => {
                    cells.clear();
                    next = 0;
                }
                Event::Open("c", a, alone) => {
                    col = attr(a, "r").and_then(|r| column(&r)).unwrap_or(next);
                    next = col + 1;
                    kind = attr(a, "t").unwrap_or(Cow::Borrowed("n"));
                    shown = attr(a, "s").and_then(|s| s.parse::<usize>().ok()).and_then(|s| self.styles.get(s).copied()).unwrap_or(Shown::Number);
                    value.clear();
                    if alone {
                        kind = Cow::Borrowed("");
                    }
                }
                Event::Open("rPh", _, false) => phonetic = true,
                Event::Close("rPh") => phonetic = false,
                Event::Open("v" | "t", _, alone) => taking = !alone && !phonetic,
                Event::Close("v" | "t") => taking = false,
                Event::Text(t) if taking => value.push_str(&plain(t)),
                Event::Close("c") => {
                    let cell = self.cell(&kind, shown, &value);
                    if cell != Cell::Empty && col < COLUMNS {
                        cells.push((col, cell));
                    }
                }
                Event::Close("row") if !cells.is_empty() && !row(&cells) => return,
                _ => {}
            }
        }
    }

    fn cell(&self, kind: &str, shown: Shown, value: &str) -> Cell {
        let text = |t: &str| if t.trim().is_empty() { Cell::Empty } else {
            // Windows' line breaks, or a \r alone, as everyone's.
            Cell::Text(if t.contains('\r') { t.replace("\r\n", "\n").replace('\r', "\n") } else { t.to_string() })
        };
        match kind {
            "s" => value.trim().parse::<usize>().ok().and_then(|i| self.strings.get(i)).map_or(Cell::Empty, |t| text(t)),
            "str" | "inlineStr" => text(value),
            "b" => Cell::Bool(value.trim() == "1" || value.trim() == "true"),
            "d" => {
                let when = value.trim().trim_end_matches('Z').replace('T', " ");
                iso(&when).map_or_else(|| text(value), |s| Cell::When(s, when))
            }
            "n" => match value.trim().parse::<f64>() {
                Ok(n) if shown == Shown::Number => Cell::Num(n),
                Ok(n) => moment(n, shown, self.from_1904),
                Err(_) => Cell::Empty,
            },
            _ => Cell::Empty, // an error, or nothing
        }
    }
}

/// Whether a text is a date, a time or both, written as ISO does.
fn iso(s: &str) -> Option<Shown> {
    let digits = |t: &str, n: usize| (t.len() == n && t.bytes().all(|b| b.is_ascii_digit())).then(|| t.parse::<i64>().ok()).flatten();
    let date = |t: &str| {
        let mut p = t.splitn(3, '-');
        let (y, m, d) = (digits(p.next()?, 4)?, digits(p.next()?, 2)?, digits(p.next()?, 2)?);
        let real = (1..=12).contains(&m) && (1..=31).contains(&d) && crate::verify::civil_from_days(crate::audit::days_from_civil(y, m, d)) == (y, m, d);
        real.then_some(())
    };
    let time = |t: &str| {
        let (t, part) = t.split_once('.').unwrap_or((t, "0"));
        let mut p = t.splitn(3, ':');
        let (h, m, s) = (digits(p.next()?, 2)?, digits(p.next()?, 2)?, p.next().map_or(Some(0), |s| digits(s, 2))?);
        (h < 24 && m < 60 && s < 60 && (1..=9).contains(&part.len()) && digits(part, part.len()).is_some()).then_some(())
    };
    match s.split_once(' ') {
        Some((d, t)) => date(d).and(time(t)).map(|_| Shown::DateTime),
        None => date(s).map(|_| Shown::Date).or_else(|| time(s).map(|_| Shown::Time)),
    }
}

/// The column of a cell's name, from 0: B12 is 1.
fn column(name: &str) -> Option<usize> {
    let letters = name.bytes().take_while(u8::is_ascii_alphabetic).take(4);
    letters.fold(None, |n: Option<usize>, b| Some(n.map_or(0, |n| n + 1) * 26 + usize::from(b.to_ascii_uppercase() - b'A')))
}

/// A column's letters, as Excel shows them: 1 is B.
fn letters(mut n: usize) -> String {
    let mut out = Vec::new();
    loop {
        out.insert(0, char::from(b'A' + (n % 26) as u8));
        if n < 26 {
            return out.into_iter().collect();
        }
        n = n / 26 - 1;
    }
}

fn shared_strings(text: &str) -> Vec<String> {
    let (mut out, mut one, mut taking, mut phonetic) = (Vec::new(), String::new(), false, false);
    for e in xml(text) {
        match e {
            Event::Open("si", _, true) => out.push(String::new()),
            Event::Open("si", ..) => one.clear(),
            Event::Close("si") => out.push(std::mem::take(&mut one)),
            Event::Open("rPh", _, false) => phonetic = true, // how to read it (Japanese)
            Event::Close("rPh") => phonetic = false,
            Event::Open("t", _, alone) => taking = !alone && !phonetic,
            Event::Close("t") => taking = false,
            Event::Text(t) if taking => one.push_str(&plain(t)),
            _ => {}
        }
    }
    out
}

/// How each of the workbook's cell styles shows a number.
fn styles(text: &str) -> Vec<Shown> {
    let (mut own, mut out, mut cells) = (HashMap::new(), Vec::new(), false);
    for e in xml(text) {
        match e {
            Event::Open("numFmt", a, _) => {
                if let (Some(id), Some(code)) = (attr(a, "numFmtId"), attr(a, "formatCode")) {
                    own.insert(id.into_owned(), shown_as(&code));
                }
            }
            Event::Open("cellXfs", _, alone) => cells = !alone,
            Event::Close("cellXfs") => cells = false,
            Event::Open("xf", a, _) if cells => {
                let id = attr(a, "numFmtId").unwrap_or(Cow::Borrowed("0"));
                out.push(own.get(id.as_ref()).copied().unwrap_or_else(|| match id.parse::<u32>().unwrap_or(0) {
                    14..=17 | 27..=36 | 50..=58 => Shown::Date,
                    18..=21 | 45..=47 => Shown::Time,
                    22 => Shown::DateTime,
                    _ => Shown::Number,
                }));
            }
            _ => {}
        }
    }
    out
}

/// What a format code shows: the letters of a date or a time in its first part, out of
/// quotes and brackets ("d" in [Red] isn't a day; [h] is hours).
fn shown_as(code: &str) -> Shown {
    let (mut date, mut time, mut month) = (false, false, false);
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        match c.to_ascii_lowercase() {
            ';' => break,
            '"' => {
                chars.by_ref().find(|c| *c == '"');
            }
            '\\' | '_' | '*' => {
                chars.next();
            }
            '[' => {
                let inside: String = chars.by_ref().take_while(|c| *c != ']').collect();
                time |= !inside.is_empty() && inside.chars().all(|c| matches!(c.to_ascii_lowercase(), 'h' | 'm' | 's'));
            }
            'y' | 'd' => date = true,
            'h' | 's' => time = true,
            'm' => month = true,
            'g' | 'e' | '0' | '#' | '?' if !date && !time && !month => return Shown::Number, // General, 0.00E+00
            _ => {}
        }
    }
    match (date || month && !time, time) {
        (true, true) => Shown::DateTime,
        (true, false) => Shown::Date,
        (false, true) => Shown::Time,
        (false, false) => Shown::Number,
    }
}

/// A number Excel shows as a date or a time: days since 1900 (or 1904), and their fraction.
fn moment(n: f64, shown: Shown, from_1904: bool) -> Cell {
    if !(0.0..2_958_466.0).contains(&n) {
        return Cell::Num(n); // Excel itself shows ##### there
    }
    let ms = (n * 86_400_000.0).round() as i64;
    let (day, ms) = (ms.div_euclid(86_400_000), ms.rem_euclid(86_400_000));
    let clock = |hours: i64| {
        let (m, s, left) = (ms / 60_000 % 60, ms / 1000 % 60, ms % 1000);
        format!("{hours:02}:{m:02}:{s:02}{}", if left == 0 { String::new() } else { format!(".{left:03}") })
    };
    if shown == Shown::Time && day < 1000 {
        // More than a day is how long something took (26:30:00), not an hour of the day.
        return if day == 0 { Cell::When(Shown::Time, clock(ms / 3_600_000)) } else { Cell::Text(clock(day * 24 + ms / 3_600_000)) };
    }
    // Excel's 1900 has a February 29 that never was: its first 60 days are one off.
    let start = if from_1904 { -24_107 } else if day < 60 { -25_568 } else { -25_569 };
    let (y, m, d) = crate::verify::civil_from_days(start + day);
    if shown == Shown::Date && ms == 0 {
        return Cell::When(Shown::Date, format!("{y:04}-{m:02}-{d:02}"));
    }
    Cell::When(Shown::DateTime, format!("{y:04}-{m:02}-{d:02} {}", clock(ms / 3_600_000)))
}

// --------------------------------------------------------------------------- the table

/// What a column's cells have in common, for its type in DuckDB.
#[derive(Default)]
struct Kinds {
    whole: bool,
    decimal: bool,
    logical: bool,
    date: bool,
    datetime: bool,
    time: bool,
    text: bool,
}

impl Kinds {
    fn saw(&mut self, cell: &Cell) {
        match cell {
            Cell::Empty => {}
            Cell::Num(n) if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 => self.whole = true,
            Cell::Num(_) => self.decimal = true,
            Cell::Bool(_) => self.logical = true,
            Cell::When(Shown::Date, _) => self.date = true,
            Cell::When(Shown::Time, _) => self.time = true,
            Cell::When(..) => self.datetime = true,
            Cell::Text(_) => self.text = true,
        }
    }

    fn sql(&self) -> &'static str {
        match (self.whole || self.decimal, self.logical, self.date || self.datetime, self.time, self.text) {
            (true, false, false, false, false) => if self.decimal { "DOUBLE" } else { "BIGINT" },
            (false, true, false, false, false) => "BOOLEAN",
            (false, false, true, false, false) => if self.datetime { "TIMESTAMP" } else { "DATE" },
            (false, false, false, true, false) => "TIME",
            _ => "VARCHAR",
        }
    }
}

/// A sheet's table: its columns (where, name, type) and its rows as CSV, or None when the
/// sheet has none.
struct Table {
    columns: Vec<(usize, String, &'static str)>,
    csv: String,
    /// The rows with something that are over the header, left out.
    over: usize,
}

fn table_of(book: &Book, sheet: &str) -> Result<Option<Table>, String> {
    // The header: the first row filled in more than half of what a row usually is (three in
    // four aren't fuller), so neither a title nor a row with notes at its side is taken for it.
    let mut first: Vec<Vec<(usize, Cell)>> = Vec::new();
    book.rows(sheet, |r| {
        first.push(r.to_vec());
        first.len() < LOOKED_AT
    });
    let mut filled: Vec<usize> = first.iter().map(Vec::len).collect();
    filled.sort_unstable();
    let Some(&usual) = filled.get(filled.len() * 3 / 4) else { return Ok(None) };
    let Some(mut at) = first.iter().position(|r| r.len() * 2 > usual) else { return Ok(None) };
    let named = first[at].iter().any(|(_, c)| matches!(c, Cell::Text(_)));
    if !named {
        // No header: the data starts at the first row that isn't only text, and the columns
        // go by their letters.
        at = first.iter().position(|r| r.iter().any(|(_, c)| !matches!(c, Cell::Text(_)))).unwrap_or(at);
    }
    let header: HashMap<usize, Cell> = first.swap_remove(at).into_iter().collect();
    let from = at + usize::from(named);

    let mut kinds: Vec<Kinds> = Vec::new();
    let (mut n, mut rows) = (0, 0);
    book.rows(sheet, |r| {
        n += 1;
        rows += usize::from(n > from);
        if n > from {
            for (col, cell) in r {
                if kinds.len() <= *col {
                    kinds.resize_with(*col + 1, Kinds::default);
                }
                kinds[*col].saw(cell);
            }
        }
        true
    });
    let has = |k: &Kinds| k.whole || k.decimal || k.logical || k.date || k.datetime || k.time || k.text;
    let mut names: HashSet<String> = HashSet::new();
    let mut last: HashMap<String, usize> = HashMap::new();
    let width = kinds.len().max(if named { header.keys().max().map_or(0, |c| c + 1) } else { 0 });
    let mut columns = Vec::new();
    for col in 0..width {
        let name = header.get(&col).filter(|_| named).map(|c| shown(c).split_whitespace().collect::<Vec<_>>().join(" "));
        let kind = kinds.get(col).filter(|k| has(k));
        if name.is_none() && kind.is_none() {
            continue;
        }
        let name = name.unwrap_or_else(|| letters(col));
        // Two columns with one name: DuckDB takes neither, and doesn't tell case apart.
        let mut own = name.clone();
        let i = last.entry(name.to_lowercase()).or_insert(1);
        while !names.insert(own.to_lowercase()) {
            *i += 1;
            own = format!("{name}_{i}");
        }
        columns.push((col, own, kind.map_or("VARCHAR", Kinds::sql)));
    }

    let large = || tr("the sheet is too large to open here", "la hoja es demasiado grande para abrirla aquí").to_string();
    if rows.saturating_mul(columns.len()) > CELLS {
        return Err(large());
    }
    let (mut csv, mut n) = (String::new(), 0);
    book.rows(sheet, |r| {
        n += 1;
        if n <= from {
            return true;
        }
        let mut cells = r.iter().peekable();
        for (i, (col, _, ty)) in columns.iter().enumerate() {
            if i > 0 {
                csv.push(',');
            }
            while cells.peek().is_some_and(|(c, _)| c < col) {
                cells.next();
            }
            match cells.peek().filter(|(c, _)| c == col).map(|(_, cell)| cell) {
                Some(Cell::Text(t)) => {
                    csv.push('"');
                    csv.push_str(&t.replace('"', "\"\""));
                    csv.push('"');
                }
                // A date among dates with hours.
                Some(Cell::When(Shown::Date, d)) if *ty == "TIMESTAMP" => {
                    let _ = write!(csv, "{d} 00:00:00");
                }
                Some(cell) => csv.push_str(&shown(cell)),
                None => {}
            }
        }
        csv.push('\n');
        csv.len() <= MOST // the same long text in many cells adds up
    });
    if csv.len() > MOST {
        return Err(large());
    }
    Ok(Some(Table { columns, csv, over: at }))
}

fn shown(cell: &Cell) -> String {
    match cell {
        Cell::Empty => String::new(),
        Cell::Num(n) => n.to_string(),
        Cell::Bool(b) => b.to_string(),
        Cell::When(_, t) | Cell::Text(t) => t.clone(),
    }
}

/// The names of a workbook's sheets, in its order.
pub(crate) fn sheets(path: &Path) -> Result<Vec<String>, String> {
    Ok(Book::open(path)?.sheets.into_iter().map(|(n, _)| n).collect())
}

/// A workbook's sheet as a Parquet file, the sheet's name, and how many rows over its header
/// were left out: the one asked for, by its name or its number, or the first one that has
/// something.
pub(crate) fn as_table(path: &Path, wanted: Option<&str>) -> Result<(PathBuf, String, usize), String> {
    let book = Book::open(path)?;
    let named = |w: &str| book.sheets.iter().find(|(n, _)| n == w).or_else(|| book.sheets.iter().find(|(n, _)| n.to_lowercase() == w.to_lowercase()))
        .or_else(|| w.parse::<usize>().ok().and_then(|i| book.sheets.get(i.checked_sub(1)?)));
    let asked: Vec<&(String, String)> = match wanted {
        Some(w) => vec![named(w).ok_or_else(|| {
            let all = book.sheets.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>().join(", ");
            trf!("no sheet {w}; it has: {all}", "no hay una hoja {w}; tiene: {all}")
        })?],
        None => book.sheets.iter().collect(),
    };
    let dir = env::state_dir().join("sheets");
    env::make_private(&env::state_dir());
    env::make_private(&dir);
    let changed = std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    for (name, part) in asked {
        let id = crate::mirador::fnv(format!("{}|{changed}|{}|{name}", path.display(), book.zip.len()).as_bytes());
        // The rows left out go in the copy's name: 0123456789abcdef-3.parquet.
        let kept = std::fs::read_dir(&dir).into_iter().flatten().flatten().find_map(|e| {
            let over = e.file_name().to_str()?.strip_prefix(&format!("{id:016x}-"))?.strip_suffix(".parquet")?.parse().ok()?;
            Some((e.path(), over))
        });
        if let Some((file, over)) = kept {
            // Used again: it is the last one to go.
            let _ = std::fs::File::options().append(true).open(&file).and_then(|f| f.set_modified(SystemTime::now()));
            return Ok((file, name.clone(), over));
        }
        let Some(table) = table_of(&book, &book.sheet(part)?)? else { continue };
        let file = dir.join(format!("{id:016x}-{}.parquet", table.over));
        tidy(&dir);
        save(&table, &file)?;
        return Ok((file, name.clone(), table.over));
    }
    Err(match wanted {
        Some(w) => trf!("the sheet {w} is empty", "la hoja {w} está vacía"),
        None => trf!("{} has no data in its sheets", "{} no tiene datos en sus hojas", path.display()),
    })
}

fn save(table: &Table, file: &Path) -> Result<(), String> {
    let mark = env::random_hex(4);
    let (csv, new) = (file.with_extension(format!("{mark}.csv")), file.with_extension(format!("{mark}.new")));
    let of = |i: usize| format!("c{i}");
    let types = table.columns.iter().enumerate().map(|(i, (.., ty))| format!("{}: '{ty}'", of(i))).collect::<Vec<_>>().join(", ");
    let names = table.columns.iter().enumerate().map(|(i, (_, name, _))| format!("{} AS {}", of(i), sql_ident(name))).collect::<Vec<_>>().join(", ");
    let done = env::write_private(&csv, table.csv.as_bytes()).map_err(|e| e.to_string()).and_then(|_| duck(&format!(
        "COPY (SELECT {names} FROM read_csv({}, auto_detect = false, header = false, delim = ',', quote = '\"', escape = '\"', nullstr = '', \
         null_padding = false, max_line_size = 100000000, columns = {{{types}}})) TO {} (FORMAT parquet)",
        sql_lit(&csv.to_string_lossy()), sql_lit(&new.to_string_lossy()))));
    let _ = std::fs::remove_file(&csv);
    let done = done.and_then(|_| {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&new, std::fs::Permissions::from_mode(0o600));
        std::fs::rename(&new, file).map_err(|e| e.to_string())
    });
    if done.is_err() {
        let _ = std::fs::remove_file(&new);
    }
    done
}

/// Room for one more: the newest ones stay, for a day.
fn tidy(dir: &Path) {
    let mut all: Vec<(SystemTime, PathBuf)> = std::fs::read_dir(dir).into_iter().flatten().flatten()
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    all.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
    for (i, (time, path)) in all.iter().enumerate() {
        if i + 1 >= KEPT || time.elapsed().is_ok_and(|e| e > KEPT_FOR) {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Forget the sheets nobody opened in a day: they hold your data (a console calls it as
/// it starts, as for the jobs).
pub(crate) fn remove_old() {
    for e in std::fs::read_dir(env::state_dir().join("sheets")).into_iter().flatten().flatten() {
        if e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|e| e > KEPT_FOR)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cell(value: &str) -> String {
        format!("<c><v>{value}</v></c>")
    }

    fn book(strings: &[&str], styles: &[Shown]) -> Book {
        Book { zip: Vec::new(), sheets: Vec::new(), strings: strings.iter().map(|s| s.to_string()).collect(), styles: styles.to_vec(), from_1904: false }
    }

    /// A title over the table stays out; each column has the type its cells share, a gap is
    /// a missing value, an error too, and the same name twice gets a number.
    #[test]
    fn a_sheet_is_read_as_a_table() {
        let b = book(&["Informe 2024", "id", "Fecha", "nota", "Nota", "a, \"b\"", "s/i"], &[Shown::Number, Shown::Date]);
        let sheet = r#"<x:worksheet xmlns:x="m"><x:sheetData><x:row r="1"><x:c r="B1" t="s"><x:v>0</x:v></x:c></x:row>
            <row r="3"><c r="B3" t="s"><v>1</v></c><c r="C3" t="s"><v>2</v></c><c r="D3" t="s"><v>3</v></c><c r="E3" t="s"><v>4</v></c><c r="G3" s="0"/></row>
            <row r="4"><c r="B4"><v>1</v></c><c r="C4" s="1"><v>45351</v></c><c r="D4" t="s"><v>5</v></c><c r="E4"><v>7</v></c><c r="F4" t="b"><v>1</v></c></row>
            <row r="5"/><row r="6"><c r="B6"><v>2.5</v></c><c r="D6" t="e"><v>#N/A</v></c><c r="E6" t="s"><v>6</v></c></row></x:sheetData></x:worksheet>"#;
        let t = table_of(&b, sheet).unwrap().unwrap();
        let columns: Vec<(usize, &str, &str)> = t.columns.iter().map(|(c, n, ty)| (*c, n.as_str(), *ty)).collect();
        assert_eq!(columns, [(1, "id", "DOUBLE"), (2, "Fecha", "DATE"), (3, "nota", "VARCHAR"), (4, "Nota_2", "VARCHAR"), (5, "F", "BOOLEAN")]);
        assert_eq!(t.csv, "1,2024-02-29,\"a, \"\"b\"\"\",7,true\n2.5,,,\"s/i\",\n");
        // Numbers alone have no header, and cells may not say where they are.
        let t = table_of(&b, &format!("<row>{}{}</row><row>{}{}</row>", cell("1"), cell("2"), cell("3"), cell("4"))).unwrap().unwrap();
        assert_eq!((t.columns[0].1.as_str(), t.columns[1].1.as_str(), t.csv.as_str()), ("A", "B", "1,2\n3,4\n"));
        assert!(table_of(&b, "<sheetData/>").unwrap().is_none());
    }

    #[test]
    fn dates_and_times_are_the_ones_excel_shows() {
        let when = |n: f64, s: Shown, old: bool| shown(&moment(n, s, old));
        assert_eq!([1.0, 59.0, 61.0, 45351.0].map(|n| when(n, Shown::Date, false)), ["1900-01-01", "1900-02-28", "1900-03-01", "2024-02-29"]);
        assert_eq!(when(0.0, Shown::Date, true), "1904-01-01");
        assert_eq!(when(45292.4375, Shown::DateTime, false), "2024-01-01 10:30:00");
        assert_eq!((when(0.4375, Shown::Time, false), when(26.5 / 24.0, Shown::Time, false)), ("10:30:00".into(), "26:30:00".into()));
        for (code, is) in [("General", Shown::Number), ("0.00", Shown::Number), ("#,##0 \"days\"", Shown::Number), ("[Red]0.0", Shown::Number), ("0.00E+00", Shown::Number),
                           ("dd-mm-yyyy", Shown::Date), ("mmm", Shown::Date), ("[$-340A]d \"de\" mmmm", Shown::Date), ("[h]:mm", Shown::Time), ("mm:ss.0", Shown::Time),
                           ("dd/mm/yyyy hh:mm", Shown::DateTime)] {
            assert_eq!(shown_as(code), is, "{code}");
        }
    }

    #[test]
    fn excels_xml_is_read_as_excel_does() {
        assert_eq!(shared_strings("<sst><si><t>a &amp; b</t></si><si/><si><r><t xml:space=\"preserve\">c </t></r><r><t>&#241;&#xF1;</t></r><rPh><t>no</t></rPh></si></sst>"), ["a & b", "", "c ññ"]);
        assert_eq!(plain("x_x000A_y_x_&bad &lt"), "x\ny_x_&bad &lt");
        assert_eq!(attr(r#" r:id="rId1" name='a > "b"' r="B2""#, "name").as_deref(), Some("a > \"b\""));
        assert_eq!(attr(r#" r:id="rId1" r="B2""#, "r").as_deref(), Some("B2"));
        assert_eq!((column("A1"), column("Z9"), column("AA10"), column("XFD1"), column("12")), (Some(0), Some(25), Some(26), Some(16383), None));
        assert_eq!([0, 25, 26, 16383].map(letters), ["A", "Z", "AA", "XFD"]);
        // Cut anywhere, it ends: no loop, no panic.
        let whole = "<a b=\"1\"><!-- c --><![CDATA[d]]><e/>ñ&amp;</a>";
        for i in (0..whole.len()).filter(|i| whole.is_char_boundary(*i)) {
            xml(&whole[..i]).for_each(drop);
        }
    }

    /// A whole workbook, from its file to the Parquet the viewer reads: the sheets you can
    /// see in Excel, wherever its parts are, and what a cell can hold (quotes, lines, commas).
    #[test]
    fn a_workbook_becomes_a_parquet_file() {
        let _one = crate::duckdb::TESTS.lock().unwrap_or_else(|e| e.into_inner());
        let dir = crate::testdir::Gone::empty(std::env::temp_dir().join(format!("corral-excel-{}", std::process::id())));
        std::fs::create_dir_all(&dir.0).unwrap();
        let file = dir.0.join("book.XLSX");
        std::fs::write(&file, crate::zip::stored(&[
            ("xl/workbook.xml", r#"<workbook xmlns:r="o"><sheets><sheet name="Hidden" state="hidden" r:id="a"/><sheet name="A &amp; B" sheetId="2" r:id="b"/><sheet name="Chart" r:id="c"/></sheets></workbook>"#),
            ("xl/_rels/workbook.xml.rels", r#"<Relationships><Relationship Id="a" Type="t/worksheet" Target="worksheets/1.xml"/><Relationship Id="b" Type="t/worksheet" Target="/xl/worksheets/2.xml"/>
                <Relationship Id="c" Type="t/chartsheet" Target="c.xml"/><Relationship Id="s" Type="t/sharedStrings" Target="sharedStrings.xml"/></Relationships>"#),
            ("xl/sharedStrings.xml", "<sst><si><t>name</t></si><si><t>n</t></si><si><t>x, \"y\"\nñ</t></si></sst>"),
            ("xl/worksheets/2.xml", r#"<sheetData><row><c t="s"><v>0</v></c><c t="s"><v>1</v></c></row><row><c t="s"><v>2</v></c><c><v>9007199254740000</v></c></row><row><c t="inlineStr"><is><t>z</t></is></c></row></sheetData>"#),
        ])).unwrap();
        assert!(is_book(&file) && !is_book(Path::new("a.xls")));
        let book = Book::open(&file).unwrap();
        assert_eq!(book.sheets, [("A & B".to_string(), "xl/worksheets/2.xml".to_string())]);
        let table = table_of(&book, &book.sheet("xl/worksheets/2.xml").unwrap()).unwrap().unwrap();
        let parquet = dir.0.join("one.parquet");
        save(&table, &parquet).unwrap();
        let rows = duck(&format!("SELECT name, n, typeof(n) AS ty FROM read_parquet({})", sql_lit(&parquet.to_string_lossy()))).unwrap();
        assert_eq!(rows.to_json(), r#"[{"name":"x, \"y\"\nñ","n":9007199254740000,"ty":"BIGINT"},{"name":"z","n":null,"ty":"BIGINT"}]"#);
        assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 2, "only the book and its table are left");
        std::fs::write(&file, b"\xd0\xcf\x11\xe0old").unwrap();
        assert!(Book::open(&file).is_err_and(|e| e.contains(".xls")));
    }

    /// What a review found: rows lost, sheets that didn't open, and workbooks made to harm.
    #[test]
    fn a_workbook_as_people_and_others_make_them() {
        let b = book(&["id", "name", "x", "note", "Informe", "a_x0000_b\r\nc"].map(|s| plain(s).into_owned()).each_ref().map(|s| s.as_str()), &[]);
        let s = |i: usize| format!("<c t=\"s\"><v>{i}</v></c>");
        let row = |cells: &[String]| format!("<row>{}</row>", cells.concat());
        let read = |rows: &[String]| table_of(&b, &rows.concat()).unwrap().unwrap();
        let names = |t: &Table| t.columns.iter().map(|(_, n, _)| n.clone()).collect::<Vec<_>>();
        // A row with notes at its side isn't the header, and what is left out over it is told.
        let data = |n: &str| row(&[cell(n), s(2)]);
        let t = read(&[row(&[s(4)]), row(&[s(0), s(1)]), data("1"), data("2"), row(&[cell("3"), s(2), s(2), s(3)]), data("4"), data("5")]);
        assert_eq!((names(&t), t.csv.lines().count(), t.over), (["id", "name", "C", "D"].map(String::from).to_vec(), 5, 1));
        // Without a header, no row of numbers is lost.
        let t = read(&(1..=5).map(|n| row(&vec![cell("1"); n])).collect::<Vec<_>>());
        assert_eq!((t.csv.lines().count(), t.over), (5, 0));
        // Excel's NUL and Windows' line breaks.
        assert_eq!(b.cell("s", Shown::Number, "5"), Cell::Text("a\u{fffd}b\nc".into()));
        assert_eq!(text_of(b"a\0b".to_vec()), "a b");
        // ISO dates, and what only looks like one.
        let d = |v: &str| b.cell("d", Shown::Number, v);
        assert_eq!(d("10:30:00"), Cell::When(Shown::Time, "10:30:00".into()));
        assert_eq!(d("2024-02-29T10:30:00.5Z"), Cell::When(Shown::DateTime, "2024-02-29 10:30:00.5".into()));
        assert_eq!((d("2024-02-29"), d("2023-02-29"), d("1,2")), (Cell::When(Shown::Date, "2024-02-29".into()), Cell::Text("2023-02-29".into()), Cell::Text("1,2".into())));
        // Beyond Excel's last column there is nothing, and what grows with the square of a text doesn't.
        assert_eq!(names(&read(&[format!("<row><c r=\"A1\" t=\"s\"><v>0</v></c><c r=\"ZZZZ1\" t=\"s\"><v>1</v></c></row>")])), ["id"]);
        let start = std::time::Instant::now();
        assert_eq!(plain(&"&".repeat(2_000_000)).len(), 2_000_000);
        let t = read(&[row(&vec![s(0); COLUMNS]), row(&[cell("1")])]);
        assert_eq!((t.columns.len(), t.columns[COLUMNS - 1].1.as_str()), (COLUMNS, "id_16384"));
        assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
        // The same text in many cells: refused before it fills the memory.
        let large = book(&["t", &"x".repeat(1 << 20)], &[]);
        assert!(table_of(&large, &format!("{}{}", row(&[s(0)]), row(&[s(1)]).repeat(1100))).is_err());
    }
}
