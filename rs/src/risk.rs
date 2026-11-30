//! What in an agent's request the balanced profile asks about (`agents balanced`): code
//! that reaches outside the session (files, system commands, the network, packages, the
//! working folder or the environment), that reads credentials, that sends data out by
//! the clipboard or email, that hides what it runs (eval, do.call, exec, __import__…),
//! that removes objects or ends the session, that drops, invents or samples data (which
//! can bias the analysis unseen), and SQL that isn't a query. Everything else, which is
//! most of an analysis (reading, transforming, modelling, plotting, creating and
//! changing objects), runs without asking. Choices that only context can judge (a filter
//! that changes the population, recoding, a threshold picked after seeing results) are
//! the agent's to propose, by the skill's rules.
//!
//! It reads the code: comments and the contents of strings are set aside first, so a
//! word in a title or a comment doesn't count, and then the calls are matched by name.
//! That makes it a convenience, not a barrier: code bent on hiding a write can get past
//! it, which is why the sensitive profile keeps asking for every request.

use crate::i18n::tr;

/// One reason a request needs your approval in the balanced profile: its kind (`files`,
/// `network`…, what the audit log and the session's allowances keep) and the line the
/// popup shows, naming what was found ("writes or moves files: write.csv").
#[derive(Clone, Debug, PartialEq)]
pub struct Reason {
    pub kind: &'static str,
    pub text: String,
}

/// Why a request needs your approval in the balanced profile: one reason per kind of
/// risk. Empty when it can run without asking. `lang` is the language of `code`: r,
/// python or sql.
pub fn reasons(code: &str, lang: &str) -> Vec<Reason> {
    let found = match lang {
        "sql" => sql_findings(code),
        "python" => python_findings(code),
        _ => r_findings(code),
    };
    let mut out: Vec<(Kind, Vec<String>)> = Vec::new();
    for (kind, what) in found {
        match out.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, list)) if !list.contains(&what) => list.push(what),
            Some(_) => {}
            None => out.push((kind, vec![what])),
        }
    }
    out.sort_by_key(|(k, _)| *k as u8);
    out.into_iter().map(|(kind, what)| Reason { kind: kind.id(), text: format!("{}: {}", kind.words(), what.join(", ")) }).collect()
}

/// The kinds you can allow for the rest of a session from the popup, and what the popup
/// calls them: only writing files, which an analysis repeats (each plot it saves, each
/// table it exports) and which is easy to undo. Everything else asks every time: deleting
/// files, system commands, the network, installing packages (each one is code from
/// someone else, so you see which before it comes in), credentials, sending data out,
/// hidden code, removing objects, choices that can bias the analysis and SQL that changes
/// data.
pub fn allowable(kind: &str) -> Option<&'static str> {
    match kind {
        "files" => Some(tr("writing files", "escribir archivos")),
        _ => None,
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Kind {
    Files,
    Deletes,
    System,
    Network,
    Packages,
    Environment,
    Database,
    Secrets,
    Exports,
    Dynamic,
    Destroys,
    Bias,
}

impl Kind {
    fn words(self) -> &'static str {
        match self {
            Kind::Files => tr("writes or moves files", "escribe o mueve archivos"),
            Kind::Deletes => tr("deletes files", "borra archivos"),
            Kind::System => tr("runs system commands", "ejecuta comandos del sistema"),
            Kind::Network => tr("reaches the network", "se conecta a la red"),
            Kind::Packages => tr("installs or removes packages", "instala o quita paquetes"),
            Kind::Environment => tr("changes the working folder or the environment", "cambia la carpeta de trabajo o el entorno"),
            Kind::Database => tr("changes data or files through SQL", "cambia datos o archivos con SQL"),
            Kind::Secrets => tr("reads credentials or secret files", "lee credenciales o archivos secretos"),
            Kind::Exports => tr("sends data out by the clipboard or email", "saca datos por el portapapeles o el correo"),
            Kind::Dynamic => tr("runs code it builds or hides", "ejecuta código que arma u oculta"),
            Kind::Destroys => tr("removes objects or ends the session", "borra objetos o termina la sesión"),
            Kind::Bias => tr("drops, invents or samples data, which can bias the analysis", "descarta, inventa o muestrea datos, lo que puede sesgar el análisis"),
        }
    }

    fn id(self) -> &'static str {
        match self {
            Kind::Files => "files",
            Kind::Deletes => "deletes",
            Kind::System => "system",
            Kind::Network => "network",
            Kind::Packages => "packages",
            Kind::Environment => "environment",
            Kind::Database => "database",
            Kind::Secrets => "secrets",
            Kind::Exports => "exports",
            Kind::Dynamic => "dynamic",
            Kind::Destroys => "destroys",
            Kind::Bias => "bias",
        }
    }
}

type Findings = Vec<(Kind, String)>;

// ----------------------------------------------------------------------- reading code

/// Code with its comments taken out and each string's contents set aside: `text` keeps
/// the code's shape (a string becomes "" in place), `strings` the contents, in order.
struct Read {
    text: String,
    strings: Vec<String>,
}

/// R and Python: `#` comments; '…' and "…" strings with backslash escapes; Python's
/// triple quotes and r/b/f/u prefixes; R's raw strings r"(…)".
fn read_code(code: &str, python: bool) -> Read {
    let c: Vec<char> = code.chars().collect();
    let (mut text, mut strings) = (String::new(), Vec::new());
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        if ch == '#' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            continue;
        }
        // R's raw string: r"(...)", R'[...]', with dashes allowed before the bracket.
        if !python && (ch == 'r' || ch == 'R') && i + 2 < c.len() && (c[i + 1] == '"' || c[i + 1] == '\'')
            && !prev_is_ident(&c, i) {
            let quote = c[i + 1];
            let mut j = i + 2;
            let mut dashes = 0;
            while j < c.len() && c[j] == '-' {
                dashes += 1;
                j += 1;
            }
            if j < c.len() && matches!(c[j], '(' | '[' | '{') {
                let close = match c[j] { '(' => ')', '[' => ']', _ => '}' };
                let end: String = std::iter::once(close).chain(std::iter::repeat('-').take(dashes)).chain(std::iter::once(quote)).collect();
                let rest: String = c[j + 1..].iter().collect();
                let (body, skip) = match rest.find(&end) {
                    Some(at) => (rest[..at].to_string(), rest[..at].chars().count() + end.chars().count()),
                    None => (rest.clone(), rest.chars().count()),
                };
                strings.push(body);
                text.push_str("\"\"");
                i = j + 1 + skip;
                continue;
            }
        }
        // Python's string prefixes, then the quote.
        let mut q = i;
        if python {
            while q < c.len() && q - i < 2 && matches!(c[q], 'r' | 'R' | 'b' | 'B' | 'f' | 'F' | 'u' | 'U') {
                q += 1;
            }
            if q > i && (q >= c.len() || !(c[q] == '"' || c[q] == '\'') || prev_is_ident(&c, i)) {
                q = i;
            }
        }
        if q < c.len() && (c[q] == '"' || c[q] == '\'') {
            let quote = c[q];
            let triple = python && q + 2 < c.len() && c[q + 1] == quote && c[q + 2] == quote;
            let raw = python && c[i..q].iter().any(|p| matches!(p, 'r' | 'R'));
            let mut j = q + if triple { 3 } else { 1 };
            let mut body = String::new();
            loop {
                if j >= c.len() {
                    break;
                }
                if c[j] == '\\' && !raw && j + 1 < c.len() {
                    body.push(c[j + 1]);
                    j += 2;
                    continue;
                }
                if triple {
                    if c[j] == quote && j + 2 < c.len() && c[j + 1] == quote && c[j + 2] == quote {
                        j += 3;
                        break;
                    }
                } else if c[j] == quote {
                    j += 1;
                    break;
                }
                body.push(c[j]);
                j += 1;
            }
            strings.push(body);
            text.push_str("\"\"");
            i = j;
            continue;
        }
        text.push(ch);
        i += 1;
    }
    Read { text, strings }
}

fn prev_is_ident(c: &[char], i: usize) -> bool {
    i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_' || c[i - 1] == '.')
}

/// A name and whether a call follows it: `write.csv(`, `readr::write_csv (`, `os.remove(`.
/// R names keep their dots and `pkg::`; Python's dotted names stay whole.
fn names(text: &str) -> Vec<(String, bool)> {
    names_at(text).into_iter().map(|(name, call, _)| (name, call)).collect()
}

/// As names(), with where each starts (its index among the text's characters).
fn names_at(text: &str) -> Vec<(String, bool, usize)> {
    let c: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < c.len() {
        let start_ok = c[i].is_alphabetic() || c[i] == '_' || (c[i] == '.' && i + 1 < c.len() && c[i + 1].is_alphabetic());
        if start_ok && !(i > 0 && (c[i - 1].is_alphanumeric() || c[i - 1] == '_' || c[i - 1] == '$' || c[i - 1] == '@')) {
            let s = i;
            // R's pkg::name and pkg:::name keep their colons; a lone colon (Python's
            // `if x: os.chdir(p)`, a slice) ends the name.
            while i < c.len() && (c[i].is_alphanumeric() || c[i] == '_' || c[i] == '.'
                || (c[i] == ':' && (c.get(i + 1) == Some(&':') || (i > 0 && c[i - 1] == ':')))) {
                i += 1;
            }
            let name: String = c[s..i].iter().collect::<String>().trim_end_matches(['.', ':']).to_string();
            let mut j = i;
            while j < c.len() && (c[j] == ' ' || c[j] == '\t') {
                j += 1;
            }
            out.push((name, j < c.len() && c[j] == '(', s));
            continue;
        }
        i += 1;
    }
    out
}

/// A string that is an address on the network: http, https, ftp, s3, gs, az, hf.
fn is_url(s: &str) -> bool {
    let s = s.trim_start().to_ascii_lowercase();
    ["http://", "https://", "ftp://", "ftps://", "s3://", "gs://", "gcs://", "az://", "abfs://", "hf://"].iter().any(|p| s.starts_with(p))
}

/// A name that says it holds a secret: password, token, secret, API key… The same
/// words Corral hides values by (secret_name in r/corral.R, SECRET_NAME in Python).
fn is_secret_name(s: &str) -> bool {
    let s = s.to_ascii_lowercase();
    // The same names as secret_name in r/corral.R and SECRET_NAME in py/corral_py.py.
    ["password", "passwd", "pwd", "secret", "token", "apikey", "api_key", "api-key", "api.key", "access_key", "access-key", "accesskey",
     "access.key", "private_key", "private-key", "privatekey", "private.key", "credential", "bearer"].iter().any(|w| s.contains(w))
}

/// A path to where credentials live: ~/.ssh, ~/.aws, .netrc, .Renviron, .env, .pgpass…
fn is_secret_path(s: &str) -> bool {
    let s = s.trim().to_ascii_lowercase();
    s.contains(".ssh/") || s.ends_with(".ssh") || s.contains("id_rsa") || s.contains("id_ed25519") || s.contains(".aws/")
        || s.ends_with(".aws") || s.ends_with(".netrc") || s.ends_with(".renviron") || s.ends_with(".pgpass")
        || s.ends_with(".git-credentials") || s.ends_with("/.env") || s == ".env" || s.ends_with("credentials.json")
}

/// What the strings in R or Python code say: an address on the network, or SQL that
/// changes data or files (in a string, only as SQL reads: "DELETE FROM", "CREATE TABLE",
/// not a title that starts with Update).
fn string_findings(strings: &[String], out: &mut Findings) {
    for s in strings {
        if is_secret_path(s) {
            out.push((Kind::Secrets, s.trim().chars().take(40).collect()));
        }
        if is_url(s) {
            let shown: String = s.trim().chars().take(40).collect();
            out.push((Kind::Network, shown));
        } else if let Some(word) = sql_change(s, true) {
            out.push((Kind::Database, word));
        }
    }
}

// ----------------------------------------------------------------------- R

/// R calls, by what they do. Names are matched without their package (readr::write_csv
/// is write_csv); the packages after them are matched whole.
const R_CALLS: &[(Kind, &[&str])] = &[
    (Kind::Files, &["write.csv", "write.csv2", "write.table", "write.xlsx", "write_xlsx", "writeLines", "writeBin", "writeChar", "write",
                    "saveRDS", "save", "save.image", "sink", "file.create", "file.rename", "file.copy", "file.append",
                    "file.symlink", "file.link", "dir.create", "Sys.chmod", "Sys.umask", "Sys.setFileTime", "fwrite",
                    "write_csv", "write_csv2", "write_tsv", "write_delim", "write_rds", "write_lines", "write_file", "write_excel_csv",
                    "write_parquet", "write_feather", "write_ipc_file", "write_ipc_stream", "write_dataset", "write_sav", "write_dta",
                    "write_sas", "write_xpt", "write_json", "write_ods", "saveWorkbook", "ggsave", "png", "pdf", "jpeg", "svg", "tiff",
                    "bmp", "cairo_pdf", "cairo_ps", "postscript", "svglite", "dev.copy", "dev.print", "saveWidget", "render", "knit",
                    "zip", "unzip", "untar", "tar", "file_move", "file_copy", "file_create", "dir_create",
                    "file_chmod", "link_create", "file_touch"]),
    (Kind::Deletes, &["file.remove", "unlink", "file_delete", "dir_delete"]),
    (Kind::System, &["system", "system2", "shell", "shell.exec", "pipe", ".Internal", ".Call", ".External", ".C", ".Fortran", "dyn.load"]),
    (Kind::Network, &["download.file", "url", "curl", "curl_download", "curl_fetch_memory", "socketConnection"]),
    (Kind::Packages, &["install.packages", "remove.packages", "update.packages", "install_github", "install_cran", "install_local",
                       "install_version", "pkg_install"]),
    (Kind::Environment, &["setwd", "Sys.setenv", "Sys.unsetenv", "Sys.setlocale"]),
    (Kind::Database, &["dbExecute", "dbSendStatement", "dbWriteTable", "dbRemoveTable", "dbAppendTable", "dbCreateTable"]),
    (Kind::Exports, &["writeClipboard", "write_clip", "send_email", "smtp_send", "send_message", "gm_send_message", "sendmail"]),
    (Kind::Dynamic, &["eval", "evalq", "parse", "str2lang", "str2expression", "do.call", "get", "get0", "mget", "match.fun", "source",
                      "sys.source", "dynGet"]),
    (Kind::Destroys, &["rm", "remove", "q", "quit", ".rs.restartR"]),
];

/// R calls that drop, invent or sample data: they count only in a statement that keeps
/// the result (an assignment), not in one that only looks (head(drop_na(d))).
const R_BIAS: &[&str] = &["na.omit", "drop_na", "complete.cases", "sample", "sample_n", "sample_frac", "slice_sample", "Winsorize",
                          "winsorize", "SMOTE", "upSample", "downSample", "ovun.sample", "impute", "kNN", "missForest",
                          "na_interpolation", "na.approx", "na.locf", "fill", "mice"];
const R_BIAS_PACKAGES: &[&str] = &["mice", "missForest", "imputeTS", "simputation", "ROSE", "themis"];
/// recipes' steps that impute, drop missing values or rebalance classes.
const R_BIAS_STEPS: &[&str] = &["step_impute", "step_naomit", "step_smote", "step_upsample", "step_downsample", "step_rose", "step_adasyn"];

/// Packages any call from which counts.
const R_PACKAGES: &[(Kind, &[&str])] = &[
    (Kind::System, &["processx", "callr", "sys"]),
    (Kind::Network, &["httr", "httr2", "curl", "RCurl"]),
    (Kind::Packages, &["pak", "remotes", "devtools", "renv", "BiocManager", "pacman"]),
    (Kind::Secrets, &["keyring"]),
    (Kind::Exports, &["clipr", "blastula", "gmailr", "sendmailR", "mailR", "emayili"]),
];

/// Names that count even without a call, passed to lapply, Map or do.call as a function:
/// sapply(files, unlink). Only names no one uses for a variable.
const R_AS_VALUES: &[&str] = &["file.remove", "file.rename", "file.copy", "unlink", "system", "system2", "file.create", "dir.create",
                               "writeLines", "saveRDS", "write.csv", "download.file", "install.packages"];

fn r_findings(code: &str) -> Findings {
    let read = read_code(code, false);
    let mut out = Findings::new();
    for (name, call) in names(&read.text) {
        let (pkg, func) = match name.rfind("::") {
            Some(at) => (Some(name[..at].trim_end_matches(':').to_string()), name[at + 2..].to_string()),
            None => (None, name.clone()),
        };
        if let Some(p) = &pkg {
            if let Some((kind, _)) = R_PACKAGES.iter().find(|(_, list)| list.contains(&p.as_str())) {
                out.push((*kind, name.clone()));
                continue;
            }
        }
        if call {
            if let Some((kind, _)) = R_CALLS.iter().find(|(_, list)| list.contains(&func.as_str())) {
                out.push((*kind, func.clone()));
            }
        } else if R_AS_VALUES.contains(&func.as_str()) {
            let kind = R_CALLS.iter().find(|(_, list)| list.contains(&func.as_str())).map(|(k, _)| *k).unwrap_or(Kind::Files);
            out.push((kind, func.clone()));
        }
    }
    // cat(..., file = ) writes a file; cat alone prints.
    if calls_with_argument(&read.text, "cat", "file") {
        out.push((Kind::Files, "cat(file = )".into()));
    }
    // file("|command") runs the command, like pipe(); file("data.csv") only opens a file.
    if !calls_with_string(&read, &[("file", 0, "description")], &|s| s.trim_start().starts_with('|')).is_empty() {
        out.push((Kind::System, "file(\"|…\")".into()));
    }
    // Dropping, inventing or sampling data, in a statement that keeps the result.
    // SQL run from R and kept (sampled <- corral_sql("… USING SAMPLE 10%")): a sample too.
    // The query is the call's own first argument; the line before the call keeps it.
    let sampled = sampled_sql_calls(&read, &[("corral_sql", 0, "query"), ("dbGetQuery", 1, "statement")]);
    if !sampled.is_empty() {
        // Kept when the whole statement around the call assigns (it may start a line above).
        let mut offset = 0;
        for statement in statements(&read.text, false) {
            let at = read.text[offset..].find(statement.trim_start()).map_or(offset, |p| offset + p);
            let end = at + statement.trim_start().len();
            if sampled.iter().any(|&s| s >= at && s < end) && assigns(&statement, false) && !only_counts(&statement, false) {
                out.push((Kind::Bias, "SAMPLE".into()));
                break;
            }
            offset = end;
        }
    }
    for statement in statements(&read.text, false).iter().filter(|s| assigns(s, false) && !only_counts(s, false)) {
        for (name, call) in names(statement) {
            let (pkg, func) = match name.rfind("::") {
                Some(at) => (Some(name[..at].trim_end_matches(':')), &name[at + 2..]),
                None => (None, name.as_str()),
            };
            let by_package = pkg.is_some_and(|p| R_BIAS_PACKAGES.contains(&p));
            if by_package || (call && (R_BIAS.contains(&func) || R_BIAS_STEPS.iter().any(|p| func.starts_with(p)))) {
                out.push((Kind::Bias, func.to_string()));
            }
        }
    }
    // An environment variable whose name says it's a secret, or all of them at once.
    let reads_env = read.text.contains("Sys.getenv(");
    if reads_env && read.strings.iter().any(|s| is_secret_name(s)) {
        out.push((Kind::Secrets, "Sys.getenv".into()));
    }
    if read.text.contains("Sys.getenv()") {
        out.push((Kind::Secrets, "Sys.getenv()".into()));
    }
    string_findings(&read.strings, &mut out);
    out
}

/// Whether a call to `func` has the named argument `arg` (cat(x, file = "a.txt")).
fn calls_with_argument(text: &str, func: &str, arg: &str) -> bool {
    let c: Vec<char> = text.chars().collect();
    let f: Vec<char> = func.chars().collect();
    let mut i = 0;
    while i + f.len() < c.len() {
        let before_ok = i == 0 || !(c[i - 1].is_alphanumeric() || c[i - 1] == '_' || c[i - 1] == '.');
        if before_ok && c[i..i + f.len()] == f[..] {
            let mut j = i + f.len();
            while j < c.len() && (c[j] == ' ' || c[j] == '\t') {
                j += 1;
            }
            if j < c.len() && c[j] == '(' {
                // The call's arguments, to its closing parenthesis.
                let (mut depth, mut k) = (0, j);
                let mut args = String::new();
                while k < c.len() {
                    match c[k] {
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    if depth == 1 && k > j {
                        args.push(c[k]);
                    }
                    k += 1;
                }
                let named = args.split(',').any(|a| {
                    let a = a.trim_start();
                    a.strip_prefix(arg).is_some_and(|rest| rest.trim_start().starts_with('=') && !rest.trim_start().starts_with("=="))
                });
                if named {
                    return true;
                }
            }
        }
        i += 1;
    }
    false
}

/// Code split into statements: a newline or ; ends one, unless it is inside brackets or
/// the line ends in an operator that continues it (|>, %>%, +, ",", <-…; a backslash in
/// Python), so a pipeline over several lines stays one statement.
fn statements(text: &str, python: bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    for ch in text.chars() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        if (ch == '\n' || ch == ';') && depth <= 0 {
            let t = current.trim_end();
            let continues = if python {
                t.ends_with('\\')
            } else {
                ["%>%", "|>", "+", "-", "*", "/", ",", "=", "<-", "&", "|", "~", "%"].iter().any(|op| t.ends_with(op))
            };
            if !continues {
                if !t.trim().is_empty() {
                    out.push(std::mem::take(&mut current));
                } else {
                    current.clear();
                }
                continue;
            }
        }
        current.push(ch);
    }
    if !current.trim().is_empty() {
        out.push(current);
    }
    out
}

/// Calls that reduce data to a count or a summary: keeping their result keeps a number or
/// a description, not the rows (n <- nrow(na.omit(df)), len(df.dropna())).
/// Not print or glimpse, which give back their input, nor head or tail, which keep rows.
const R_INSPECT: &[&str] = &["nrow", "ncol", "NROW", "NCOL", "length", "dim", "sum", "mean", "median", "summary", "table", "str",
                             "any", "all", "identical", "all.equal", "nlevels", "n_distinct", "max", "min", "range",
                             "quantile", "sd", "var", "colSums", "colMeans", "rowSums", "rowMeans", "count", "tally", "skim"];
const PY_INSPECT: &[&str] = &["len", "sum", "print", "any", "all", "max", "min", "repr", "str"];
const PY_INSPECT_TAILS: &[&str] = &[".shape", ".size", ".sum()", ".mean()", ".count()", ".nunique()", ".describe()", ".value_counts()",
                                    ".info()", ".any()", ".all()"];

/// Whether what a statement keeps is only a count or a summary of the data: the outer call
/// of its right-hand side (or the last step of a pipe) is one that reduces it.
fn only_counts(statement: &str, python: bool) -> bool {
    if python && statement.chars().filter(|c| !c.is_whitespace()).collect::<String>().contains("inplace=True") {
        return false;
    }
    let s = statement.trim().trim_end_matches(';').trim();
    let rhs = if !python && s.contains("->") && !s.contains("<-") {
        s.split("->").next().unwrap_or("")
    } else if let Some(at) = s.find("<-").or_else(|| s.find(":=")) {
        &s[at + 2..]
    } else {
        // The first = outside any call: an assignment, as assigns() found it.
        let c: Vec<char> = s.chars().collect();
        let mut depth = 0i32;
        let mut cut = None;
        for i in 0..c.len() {
            match c[i] {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => depth -= 1,
                '=' if depth <= 0 && c.get(i + 1) != Some(&'=') && (i == 0 || !matches!(c[i - 1], '=' | '!' | '<' | '>')) => {
                    cut = Some(c[..=i].iter().collect::<String>().len());
                    break;
                }
                _ => {}
            }
        }
        match cut {
            Some(at) => &s[at..],
            None => return false,
        }
    };
    let rhs = rhs.trim();
    // A tuple (saved = df.dropna(), df.sum()) keeps each part: not only a count.
    let mut depth = 0i32;
    for ch in rhs.chars() {
        match ch {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => return false,
            _ => {}
        }
    }
    // The last step of a pipe, else the whole right-hand side.
    let last = rhs.rsplit("%>%").next().unwrap_or(rhs).rsplit("|>").next().unwrap_or(rhs).trim();
    if python && PY_INSPECT_TAILS.iter().any(|t| rhs.ends_with(t)) {
        return true;
    }
    if python && rhs.contains(".shape[") && rhs.ends_with(']') {
        return true;
    }
    // An outer call whose parentheses close at the end: f(…).
    let name: String = last.chars().take_while(|ch| ch.is_alphanumeric() || matches!(ch, '_' | '.' | ':')).collect();
    let after = last[name.len()..].trim_start();
    if name.is_empty() || !after.starts_with('(') || !after.ends_with(')') {
        return false;
    }
    let (mut depth, mut closes_at_end) = (0i32, false);
    for (i, ch) in after.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => {
                depth -= 1;
                if depth == 0 {
                    closes_at_end = i == after.len() - 1;
                    break;
                }
            }
            _ => {}
        }
    }
    let func = name.rsplit("::").next().unwrap_or(&name);
    closes_at_end && if python { PY_INSPECT.contains(&func) } else { R_INSPECT.contains(&func) }
}

/// Whether a statement keeps what it computes: an assignment (<-, ->, =, :=, +=…, outside
/// any call's arguments, where = names an argument) or, in Python, inplace=True.
fn assigns(statement: &str, python: bool) -> bool {
    if python && statement.chars().filter(|c| !c.is_whitespace()).collect::<String>().contains("inplace=True") {
        return true;
    }
    if !python && (statement.contains("<-") || statement.contains("->") || statement.contains(":=")) {
        return true;
    }
    let c: Vec<char> = statement.chars().collect();
    let mut depth = 0i32;
    for i in 0..c.len() {
        match c[i] {
            '(' | '{' => depth += 1,
            ')' | '}' => depth -= 1,
            '=' if depth <= 0 => {
                let prev = if i > 0 { c[i - 1] } else { ' ' };
                let next = c.get(i + 1).copied().unwrap_or(' ');
                if next != '=' && !matches!(prev, '=' | '!' | '<' | '>') {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

// ----------------------------------------------------------------------- Python

/// Methods that write wherever they are called: df.to_csv(), fig.savefig(), path.unlink().
/// Not rename or replace or remove: pandas' rename, str.replace and list.remove are
/// everyday analysis.
const PY_METHODS: &[(Kind, &[&str])] = &[
    (Kind::Files, &["to_csv", "to_json", "to_parquet", "to_excel", "to_pickle", "to_feather", "to_hdf", "to_stata", "to_orc", "to_file",
                    "write_csv", "write_parquet", "write_ipc", "write_ipc_stream", "write_json", "write_ndjson", "write_excel",
                    "write_avro", "write_delta", "write_table", "write_dataset", "sink_parquet", "sink_csv", "sink_ipc", "sink_ndjson",
                    "savefig", "save", "savez", "savez_compressed", "savetxt", "tofile", "write_text", "write_bytes", "mkdir", "makedirs", "touch", "symlink_to", "hardlink_to", "dump", "write", "writelines"]),
    (Kind::Deletes, &["unlink", "rmdir"]),
    (Kind::Database, &["to_sql", "write_database"]),
    (Kind::Exports, &["to_clipboard"]),
];

/// Python's methods and functions that drop, invent or sample data: they count only in
/// a statement that keeps the result (an assignment, or inplace=True).
const PY_BIAS_METHODS: &[&str] = &["dropna", "fillna", "interpolate", "ffill", "bfill", "sample", "drop_nulls", "fill_null", "fill_nan",
                                   "fit_resample"];
const PY_BIAS_FUNCTIONS: &[&str] = &["SimpleImputer", "KNNImputer", "IterativeImputer", "SMOTE", "ADASYN", "RandomOverSampler",
                                     "RandomUnderSampler", "resample", "winsorize"];

/// Module functions, by their full dotted name.
const PY_FUNCTIONS: &[(Kind, &[&str])] = &[
    (Kind::Deletes, &["os.remove", "os.unlink", "os.rmdir", "os.removedirs", "shutil.rmtree"]),
    (Kind::Files, &["os.rename", "os.renames", "os.replace", "os.mkdir", "os.makedirs", "os.chmod", "os.chown", "os.symlink",
                    "os.link", "os.truncate", "os.utime"]),
    (Kind::System, &["os.system", "os.popen", "os.startfile", "os.fork", "os.posix_spawn", "os.posix_spawnp", "os.execl", "os.execle",
                     "os.execlp", "os.execlpe", "os.execv", "os.execve", "os.execvp", "os.execvpe", "os.spawnl", "os.spawnle",
                     "os.spawnlp", "os.spawnlpe", "os.spawnv", "os.spawnve", "os.spawnvp", "os.spawnvpe",
                     "asyncio.create_subprocess_exec", "asyncio.create_subprocess_shell", "get_ipython"]),
    (Kind::Environment, &["os.chdir", "os.putenv", "os.unsetenv", "os.environ.update", "os.environ.pop", "os.environ.setdefault",
                          "os.environ.clear"]),
    (Kind::Database, &["sqlite3.connect", "create_engine"]),
    (Kind::Destroys, &["os.kill", "os._exit", "sys.exit", "exit", "quit"]),
    (Kind::Dynamic, &["exec", "eval", "compile", "__import__", "getattr"]),
];

/// Modules any call from which counts: subprocess.run, shutil.rmtree, requests.get.
const PY_MODULES: &[(Kind, &[&str])] = &[
    (Kind::Files, &["shutil"]),
    (Kind::System, &["subprocess", "sh", "plumbum", "pexpect", "pty"]),
    (Kind::Network, &["requests", "urllib", "httpx", "http", "socket", "aiohttp", "ftplib", "paramiko", "boto3", "botocore"]),
    (Kind::Exports, &["pyperclip", "smtplib", "yagmail"]),
    (Kind::Secrets, &["keyring"]),
    (Kind::Packages, &["pip"]),
    (Kind::Dynamic, &["importlib", "ctypes"]),
];

/// IPython's magics that reach outside the session: %pip, %%bash, %cd, %%writefile…
const PY_MAGICS: &[(Kind, &[&str])] = &[
    (Kind::Packages, &["pip", "conda", "mamba", "uv"]),
    (Kind::System, &["sx", "system", "bash", "sh", "script"]),
    (Kind::Files, &["writefile", "save", "store"]),
    (Kind::Environment, &["cd", "env", "set_env"]),
    (Kind::Dynamic, &["run", "load_ext"]),
    (Kind::Destroys, &["reset"]),
];

/// Python's imports, as the names they give: `import os as o` makes o mean os, `from os
/// import remove` makes remove mean os.remove, and `from os import *` brings every os
/// function Corral knows by its bare name. Also the code with its import statements
/// blanked, so that importing a function isn't taken for calling it.
fn python_imports(text: &str) -> (Imports, String) {
    let mut aliases = Vec::new();
    let mut body = text.to_string();
    // Statements come in order: each import is looked for from where the last one ended,
    // and its place counted in characters from there, so a long request costs once.
    let (mut cursor, mut chars_before) = (0usize, 0usize);
    for statement in statements(text, true) {
        // import or from, then a space or a line continuation (import\ on its own line).
        let trimmed = statement.trim();
        let begins = |kw: &str| trimmed.strip_prefix(kw).is_some_and(|r| r.starts_with(|c: char| c.is_whitespace() || c == '\\'));
        if !(begins("import") || begins("from")) {
            continue;
        }
        // Where it is (in characters, as names_at counts), so a later import doesn't change
        // what an earlier call meant.
        let Some(found) = body[cursor..].find(statement.trim_start()) else { continue };
        let at_byte = cursor + found;
        // Committed with the cursor only once the import is read: one skipped keeps both.
        let at = chars_before + body[cursor..at_byte].chars().count();
        // An explicit line continuation joins the import's lines; any run of spaces, tabs
        // or newlines is one space (from os import\tremove is an import too).
        let joined: String = statement.replace("\\\n", " ").replace('\\', " ").split_whitespace().collect::<Vec<_>>().join(" ");
        let line = joined.trim();
        let (module, names) = if let Some(rest) = line.strip_prefix("import ") {
            (None, rest)
        } else if let Some(rest) = line.strip_prefix("from ") {
            match rest.split_once(" import ") {
                Some((m, n)) => (Some(m.trim()), n),
                None => continue,
            }
        } else {
            continue;
        };
        let names = names.trim().trim_start_matches('(').trim_end_matches(')');
        for item in names.split(',').map(str::trim).filter(|i| !i.is_empty()) {
            let item: String = item.split_whitespace().collect::<Vec<_>>().join(" ");
            let (name, alias) = match item.split_once(" as ") {
                Some((n, a)) => (n.trim(), Some(a.trim())),
                None => (item.as_str(), None),
            };
            match (module, name) {
                // A relative import (from . import x) is the project's own code.
                (Some(m), _) if m.starts_with('.') => {}
                // Each known function's first name after the module: remove, and environ for
                // os.environ.clear, which resolve() then reads as os.remove and os.environ.
                (Some(m), "*") => {
                    let prefix = format!("{m}.");
                    for (_, list) in PY_FUNCTIONS {
                        for full in list.iter().filter(|f| f.starts_with(&prefix)) {
                            let first = full[prefix.len()..].split('.').next().unwrap_or("");
                            let binding = (first.to_string(), format!("{m}.{first}"), at);
                            if !first.is_empty() && !aliases.contains(&binding) {
                                aliases.push(binding);
                            }
                        }
                    }
                }
                (Some(m), n) => aliases.push((alias.unwrap_or(n).to_string(), format!("{m}.{n}"), at)),
                // import a.b binds a (to the real module, even after an alias of that name);
                // import a.b as c binds c to a.b.
                (None, n) => match alias {
                    Some(a) => aliases.push((a.to_string(), n.to_string(), at)),
                    None => {
                        let top = n.split('.').next().unwrap_or(n);
                        aliases.push((top.to_string(), top.to_string(), at));
                    }
                },
            }
        }
        let blank: String = statement.trim_start().chars().map(|c| if c == '\n' { '\n' } else { ' ' }).collect();
        body.replace_range(at_byte..at_byte + statement.trim_start().len(), &blank);
        cursor = at_byte + blank.len();
        chars_before = at + blank.chars().count();
    }
    let mut by_name: std::collections::HashMap<String, Vec<(usize, String)>> = std::collections::HashMap::new();
    for (alias, full, at) in aliases {
        by_name.entry(alias).or_default().push((at, full));
    }
    (Imports(by_name), body)
}

/// The names imports give, each with where it was given and what it means, in order.
struct Imports(std::collections::HashMap<String, Vec<(usize, String)>>);

/// A name with its first part read through the imports made before it (`at`): o.remove
/// is os.remove after `import os as o`.
fn resolve(imports: &Imports, name: &str, at: usize) -> String {
    let (first, rest) = name.split_once('.').map_or((name, ""), |(f, r)| (f, r));
    // The last binding of that name made before `at`.
    let full = imports.0.get(first).and_then(|made| {
        let before = made.partition_point(|(where_, _)| *where_ < at);
        before.checked_sub(1).map(|i| &made[i].1)
    });
    match full {
        Some(full) if rest.is_empty() => full.clone(),
        Some(full) => format!("{full}.{rest}"),
        None => name.to_string(),
    }
}

/// The function PY_FUNCTIONS knows by this name, read through the imports: as it is
/// (os.remove, or a bare exec), or by the bare name the list keeps for a few imported
/// ones: builtins' (exec, eval, compile…) and sqlalchemy's create_engine. Not any last
/// part: re.compile is a regular expression, not code.
fn known_function(resolved: &str) -> Option<(Kind, String)> {
    let bare = resolved.strip_prefix("builtins.")
        .or_else(|| (resolved == "sqlalchemy.create_engine" || resolved == "sqlalchemy.engine.create_engine").then_some("create_engine"));
    for candidate in [Some(resolved), bare].into_iter().flatten() {
        if let Some((kind, _)) = PY_FUNCTIONS.iter().find(|(_, list)| list.contains(&candidate)) {
            return Some((*kind, candidate.to_string()));
        }
    }
    None
}

fn python_findings(code: &str) -> Findings {
    let read = read_code(code, true);
    let mut out = Findings::new();
    // Names as the imports make them (remove after `from os import remove` is os.remove),
    // and not in the import statements themselves.
    let (aliases, body) = python_imports(&read.text);
    for (written, call, at) in names_at(&body) {
        let name = resolve(&aliases, &written, at);
        let parts: Vec<&str> = name.split('.').collect();
        let last = *parts.last().unwrap_or(&"");
        // A known function, called or kept to call later (f = os.remove), as in R.
        if parts.len() > 1 || call {
            if let Some((kind, found)) = known_function(&name) {
                out.push((kind, found));
                continue;
            }
        }
        if call {
            if parts.len() > 1 {
                // df.to_csv() or df.to_json() with no destination returns the text: nothing is written.
                if (last == "to_csv" || last == "to_json") && !names_a_destination(&read.text, last) {
                    continue;
                }
                if let Some((kind, _)) = PY_METHODS.iter().find(|(_, list)| list.contains(&last)) {
                    out.push((*kind, format!(".{last}")));
                    continue;
                }
            }
            // os.exec* and os.spawn*: every variant.
            if parts.len() == 2 && parts[0] == "os" && (last.starts_with("exec") || last.starts_with("spawn")) {
                out.push((Kind::System, name.clone()));
                continue;
            }
        }
        if let Some((kind, _)) = PY_MODULES.iter().find(|(_, list)| list.contains(&parts[0])) {
            if parts.len() > 1 || call {
                out.push((*kind, name.clone()));
            }
        }
    }
    // corral_sql() keeps its result in the session whether or not it's assigned: a sample there asks.
    if !sampled_sql_calls(&read, &[("corral_sql", 0, "query")]).is_empty() {
        out.push((Kind::Bias, "SAMPLE".into()));
    }
    // open(path, "w"): the mode is a short string of r, w, a, x, b, t and +.
    if opens_to_write(&read) {
        out.push((Kind::Files, "open(…, \"w\")".into()));
    }
    // os.environ["X"] = …
    if read.text.contains("os.environ[") && assigns_after(&read.text, "os.environ[") {
        out.push((Kind::Environment, "os.environ[…] =".into()));
    }
    for line in read.text.lines() {
        let l = line.trim_start();
        if let Some(rest) = l.strip_prefix('!') {
            let word = rest.split_whitespace().next().unwrap_or("");
            let kind = if matches!(word, "pip" | "pip3" | "uv" | "conda" | "mamba") { Kind::Packages } else { Kind::System };
            out.push((kind, format!("!{word}")));
        } else if let Some(rest) = l.strip_prefix('%') {
            let rest = rest.trim_start_matches('%');
            let word = rest.split_whitespace().next().unwrap_or("");
            if let Some((kind, _)) = PY_MAGICS.iter().find(|(_, list)| list.contains(&word)) {
                out.push((*kind, format!("%{word}")));
            }
        } else if let Some(rest) = l.strip_prefix("del ") {
            let what = rest.split([',', ';']).next().unwrap_or("").trim();
            out.push((Kind::Destroys, format!("del {what}")));
        }
    }
    if read.text.contains("globals().clear(") {
        out.push((Kind::Destroys, "globals().clear()".into()));
    }
    // Dropping, inventing or sampling data, in a statement that keeps the result.
    for statement in statements(&read.text, true).iter().filter(|s| assigns(s, true) && !only_counts(s, true)) {
        for (name, call) in names(statement) {
            let last = name.rsplit('.').next().unwrap_or(&name);
            if call && ((name.contains('.') && PY_BIAS_METHODS.contains(&last)) || PY_BIAS_FUNCTIONS.contains(&last)) {
                out.push((Kind::Bias, if name.contains('.') && PY_BIAS_METHODS.contains(&last) { format!(".{last}") } else { last.to_string() }));
            }
        }
    }
    // An environment variable whose name says it's a secret, or all of them at once.
    let reads_env = ["os.getenv(", "os.environ.get(", "os.environ["].iter().any(|p| read.text.contains(p));
    if reads_env && read.strings.iter().any(|s| is_secret_name(s)) {
        out.push((Kind::Secrets, "os.environ".into()));
    }
    let whole_env = names(&read.text).iter().any(|(n, call)| n == "os.environ" && !call)
        && read.text.match_indices("os.environ").any(|(i, _)| !read.text[i + "os.environ".len()..].starts_with(['[', '.']));
    if whole_env {
        out.push((Kind::Secrets, "os.environ".into()));
    }
    string_findings(&read.strings, &mut out);
    out
}

/// Whether some open( call has a write mode: one of the string literals among its
/// arguments is short and made of mode letters, with w, a, x or +.
fn opens_to_write(read: &Read) -> bool {
    let c: Vec<char> = read.text.chars().collect();
    let mut string_index = 0;
    let mut i = 0;
    while i < c.len() {
        if c[i] == '"' && i + 1 < c.len() && c[i + 1] == '"' {
            string_index += 1;
            i += 2;
            continue;
        }
        let at_open = c[i..].starts_with(&['o', 'p', 'e', 'n']) && !prev_is_ident(&c, i);
        if at_open {
            let mut j = i + 4;
            while j < c.len() && (c[j] == ' ' || c[j] == '\t') {
                j += 1;
            }
            if j < c.len() && c[j] == '(' {
                // Only the mode counts: the second argument, or mode=. The file's name
                // ('a', 'w.txt') is not a mode.
                let (mut depth, mut k, mut idx) = (0, j, string_index);
                let (mut arg, mut before) = (0usize, String::new());
                while k < c.len() {
                    match c[k] {
                        '(' | '[' | '{' => {
                            depth += 1;
                            if depth > 1 {
                                before.push(c[k]);
                            }
                        }
                        ')' | ']' | '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                            before.push(c[k]);
                        }
                        ',' if depth == 1 => {
                            arg += 1;
                            before.clear();
                        }
                        '"' if k + 1 < c.len() && c[k + 1] == '"' => {
                            let s = read.strings.get(idx).map(String::as_str).unwrap_or("");
                            let lead: String = before.chars().filter(|ch| !ch.is_whitespace()).collect();
                            let is_mode_arg = depth == 1 && ((arg == 1 && lead.is_empty()) || lead == "mode=");
                            let mode = !s.is_empty() && s.len() <= 3 && s.chars().all(|m| "rwabxt+".contains(m));
                            if is_mode_arg && mode && s.chars().any(|m| "wax+".contains(m)) {
                                return true;
                            }
                            idx += 1;
                            k += 2;
                            before.push_str("\"\"");
                            continue;
                        }
                        ch => before.push(ch),
                    }
                    k += 1;
                }
            }
        }
        i += 1;
    }
    false
}

/// Whether `at`[…] is followed by an assignment (= but not ==).
fn assigns_after(text: &str, at: &str) -> bool {
    text.match_indices(at).any(|(i, _)| {
        let rest = &text[i + at.len()..];
        let Some(close) = rest.find(']') else { return false };
        let after = rest[close + 1..].trim_start();
        after.starts_with('=') && !after.starts_with("==")
    })
}

/// Whether some .to_csv(…) or .to_json(…) call (`method`) names a destination: a first
/// argument given by position, or path_or_buf=. Without one, pandas returns the text.
fn names_a_destination(text: &str, method: &str) -> bool {
    text.match_indices(&format!(".{method}")).any(|(at, m)| {
        let rest = text[at + m.len()..].trim_start();
        let Some(args) = rest.strip_prefix('(') else { return false };
        let (mut depth, mut end) = (1i32, args.len());
        for (i, c) in args.char_indices() {
            match c {
                '(' | '[' | '{' => depth += 1,
                ')' | ']' | '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i;
                        break;
                    }
                }
                _ => {}
            }
        }
        let args = args[..end].trim();
        if args.is_empty() {
            return false;
        }
        let first = args.split(',').next().unwrap_or("").trim();
        let keyword = first.split_once('=').is_some_and(|(k, _)| k.trim().chars().all(|c| c.is_alphanumeric() || c == '_'));
        // None as the destination is the text too.
        let compact: String = args.chars().filter(|c| !c.is_whitespace()).collect();
        if keyword {
            compact.contains("path_or_buf=") && !compact.contains("path_or_buf=None")
        } else {
            first != "None"
        }
    })
}

// ----------------------------------------------------------------------- SQL

/// SQL statements that only read.
/// Not COMMIT, ROLLBACK, ABORT or END: with changes pending, they make them permanent or
/// throw them away, so they ask like any statement that changes data. BEGIN changes nothing.
const SQL_READS: &[&str] = &["SELECT", "WITH", "FROM", "SHOW", "DESCRIBE", "DESC", "SUMMARIZE", "EXPLAIN", "VALUES", "TABLE", "PIVOT",
                             "UNPIVOT", "BEGIN"];

/// Words that change data, files or settings when a statement starts with them, or
/// anywhere in a WITH or EXPLAIN.
const SQL_CHANGES: &[&str] = &["CREATE", "DROP", "DELETE", "UPDATE", "INSERT", "ALTER", "COPY", "ATTACH", "DETACH", "INSTALL", "LOAD",
                               "EXPORT", "IMPORT", "TRUNCATE", "MERGE"];

fn sql_findings(code: &str) -> Findings {
    let mut out = Findings::new();
    let (text, strings) = read_sql(code);
    for statement in text.split(';') {
        if let Some(word) = statement_change(statement, false) {
            out.push((Kind::Database, word));
        }
        if samples(statement) {
            out.push((Kind::Bias, "SAMPLE".into()));
        }
    }
    for s in &strings {
        if is_url(s) {
            out.push((Kind::Network, s.trim().chars().take(40).collect()));
        }
    }
    out
}

/// SQL with its comments out and its '…' strings set aside; "…" identifiers keep their
/// name.
fn read_sql(code: &str) -> (String, Vec<String>) {
    let c: Vec<char> = code.chars().collect();
    let (mut text, mut strings) = (String::new(), Vec::new());
    let mut i = 0;
    while i < c.len() {
        if c[i] == '-' && i + 1 < c.len() && c[i + 1] == '-' {
            while i < c.len() && c[i] != '\n' {
                i += 1;
            }
            continue;
        }
        if c[i] == '/' && i + 1 < c.len() && c[i + 1] == '*' {
            i += 2;
            while i + 1 < c.len() && !(c[i] == '*' && c[i + 1] == '/') {
                i += 1;
            }
            i += 2;
            text.push(' '); // SELECT/* note */1 is SELECT 1
            continue;
        }
        if c[i] == '\'' {
            let mut j = i + 1;
            let mut body = String::new();
            while j < c.len() {
                if c[j] == '\'' {
                    if j + 1 < c.len() && c[j + 1] == '\'' {
                        body.push('\'');
                        j += 2;
                        continue;
                    }
                    break;
                }
                body.push(c[j]);
                j += 1;
            }
            strings.push(body);
            text.push_str("''");
            i = j + 1;
            continue;
        }
        // A quoted identifier is a name, whatever it holds ("total; net"): a neutral word in
        // its place, so a ; or a keyword inside it never splits or changes the statement.
        if c[i] == '"' {
            let mut j = i + 1;
            while j < c.len() && c[j] != '"' {
                j += 1;
            }
            text.push_str("_quoted_");
            i = j + 1;
            continue;
        }
        text.push(c[i]);
        i += 1;
    }
    (text, strings)
}

/// Where in the code a call to one of `funcs` passes, as its first argument, SQL that takes
/// a sample: the call's offset in `read.text`. Strings there are blanked to "" in order,
/// so the call's query is the string its position counts to.
fn sampled_sql_calls(read: &Read, funcs: &[(&str, usize, &str)]) -> Vec<usize> {
    calls_with_string(read, funcs, &|q| samples(q))
}

/// Where `func` is called with a string, as its argument at `position` or named `named`,
/// for which `test` holds: each (func, position, named) in `funcs`.
fn calls_with_string(read: &Read, funcs: &[(&str, usize, &str)], test: &dyn Fn(&str) -> bool) -> Vec<usize> {
    // Where each blanked string sits, once: its index is the string's.
    let placeholders: Vec<usize> = read.text.match_indices("\"\"").map(|(i, _)| i).collect();
    let query_at = |offset: usize| placeholders.binary_search(&offset).ok().and_then(|i| read.strings.get(i));
    let mut found = Vec::new();
    for &(func, position, named) in funcs {
        for (at, m) in read.text.match_indices(func) {
            if at > 0 && read.text[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '.') {
                continue;
            }
            let rest = &read.text[at + m.len()..];
            let open = rest.len() - rest.trim_start().len();
            if !rest[open..].starts_with('(') {
                continue;
            }
            // The arguments at the call's top level: the query by its position or its name.
            let start = at + m.len() + open + 1;
            let (mut depth, mut arg, mut arg_start) = (0i32, 0usize, start);
            let mut query = None;
            for (i, ch) in read.text[start..].char_indices() {
                let i = start + i;
                match ch {
                    '(' | '[' | '{' => depth += 1,
                    ')' | ']' | '}' if depth > 0 => depth -= 1,
                    ',' | ')' if depth == 0 => {
                        let text = read.text[arg_start..i].trim();
                        let (name, value) = match text.split_once('=') {
                            Some((n, v)) if n.trim().chars().all(|c| c.is_alphanumeric() || c == '_') && !n.trim().is_empty() => (Some(n.trim()), v.trim()),
                            _ => (None, text),
                        };
                        let wanted = name.map_or(arg == position, |n| n == named);
                        // The value is the blanked string itself: its "" is the only one in the argument.
                        if wanted && value == "\"\"" {
                            query = read.text[arg_start..i].find("\"\"").and_then(|p| query_at(arg_start + p));
                        }
                        arg += 1;
                        arg_start = i + 1;
                        if ch == ')' {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if query.is_some_and(|q| test(q)) {
                found.push(at);
            }
        }
    }
    found
}

/// Whether SQL takes a sample of the data: DuckDB's USING SAMPLE or TABLESAMPLE, as words.
fn samples(sql: &str) -> bool {
    let upper = read_sql(sql).0.to_ascii_uppercase();
    let words: Vec<&str> = upper.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect();
    words.contains(&"TABLESAMPLE") || words.windows(2).any(|w| w == ["USING", "SAMPLE"])
}

/// The word that makes a SQL text change something, or None when it only reads.
/// `strict` is for a string inside R or Python code, which may be any text: it counts
/// only when it reads as SQL (DELETE FROM, CREATE TABLE, INSERT INTO, UPDATE x SET…).
fn sql_change(text: &str, strict: bool) -> Option<String> {
    let (stripped, _) = read_sql(text);
    stripped.split(';').find_map(|s| statement_change(s, strict))
}

fn statement_change(statement: &str, strict: bool) -> Option<String> {
    let words: Vec<String> = statement.split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty())
        .map(|w| w.to_ascii_uppercase()).collect();
    let first = words.first()?;
    let has = |w: &str| words.iter().any(|x| x == w);
    let next = |n: usize| words.get(n).map(String::as_str).unwrap_or("");
    const OBJECTS: &[&str] = &["TABLE", "VIEW", "SCHEMA", "INDEX", "SEQUENCE", "MACRO", "FUNCTION", "TYPE", "SECRET", "DATABASE", "OR",
                               "TEMP", "TEMPORARY", "UNIQUE", "PERSISTENT"];
    if strict {
        let reads_as_sql = match first.as_str() {
            "CREATE" | "DROP" | "ALTER" => OBJECTS.contains(&next(1)),
            "DELETE" => next(1) == "FROM",
            "INSERT" => matches!(next(1), "INTO" | "OR"),
            "UPDATE" => words.iter().take(5).any(|w| w == "SET"),
            "COPY" => has("TO") || has("FROM"),
            "ATTACH" | "DETACH" => words.len() >= 2,
            "INSTALL" | "LOAD" => (2..=4).contains(&words.len()),
            "EXPORT" | "IMPORT" => next(1) == "DATABASE",
            "TRUNCATE" => next(1) == "TABLE" || words.len() == 2,
            "MERGE" => next(1) == "INTO",
            _ => false,
        };
        return reads_as_sql.then(|| first.clone());
    }
    if SQL_CHANGES.contains(&first.as_str()) {
        return Some(first.clone());
    }
    if matches!(first.as_str(), "WITH" | "EXPLAIN") {
        return words.iter().find(|w| SQL_CHANGES.contains(&w.as_str())).cloned();
    }
    if SQL_READS.contains(&first.as_str()) {
        return None;
    }
    // Anything else (SET, PRAGMA, CALL, USE, CHECKPOINT…) changes a setting or the database.
    Some(first.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(code: &str, lang: &str) -> Vec<Kind> {
        let found = match lang {
            "sql" => sql_findings(code),
            "python" => python_findings(code),
            _ => r_findings(code),
        };
        let mut k: Vec<Kind> = found.into_iter().map(|(k, _)| k).collect();
        k.dedup();
        k
    }

    #[test]
    fn everyday_r_runs_without_asking() {
        for code in [
            "library(dplyr)\nsales <- read.csv(\"data/sales.csv\")\ncount(sales, region, wt = amount)",
            "fit <- lm(amount ~ region + product, sales)\nsummary(fit)$r.squared",
            "x <- x %>% mutate(y = log(z)) %>% filter(!is.na(y))",
            "ggplot(df, aes(x, y)) + geom_point() + labs(title = \"Update the plan\")",
            "# writeLines(x, 'f.txt') is commented out\nmean(x)",
            "cat(\"total:\", n, \"\\n\")",
            "df$source <- 'web'; url_col <- df$url; get_ids <- function(d) d$id",
            "rlang::eval_tidy(expr, data)",
            "corral_sql(\"SELECT region, sum(amount) FROM sales GROUP BY 1\")",
        ] {
            assert!(r_findings(code).is_empty(), "{code}: {:?}", r_findings(code));
        }
    }

    #[test]
    fn risky_r_asks() {
        assert_eq!(kinds("write.csv(df, \"out.csv\")", "r"), [Kind::Files]);
        assert_eq!(kinds("readr::write_csv(df, 'out.csv')", "r"), [Kind::Files]);
        assert_eq!(kinds("cat(x, file = \"log.txt\")", "r"), [Kind::Files]);
        assert_eq!(kinds("sapply(list.files(), unlink)", "r"), [Kind::Deletes]);
        assert_eq!(kinds("system(\"ls\")", "r"), [Kind::System]);
        assert_eq!(kinds("processx::run(\"ls\")", "r"), [Kind::System]);
        assert_eq!(kinds("x <- read.csv(\"https://example.org/a.csv\")", "r"), [Kind::Network]);
        assert_eq!(kinds("install.packages(\"glue\")", "r"), [Kind::Packages]);
        assert_eq!(kinds("pak::pak(\"glue\")", "r"), [Kind::Packages]);
        assert_eq!(kinds("setwd(\"/tmp\")", "r"), [Kind::Environment]);
        assert_eq!(kinds("eval(parse(text = s))", "r"), [Kind::Dynamic]);
        assert_eq!(kinds("do.call(\"unlink\", list(f))", "r"), [Kind::Dynamic]);
        assert_eq!(kinds("rm(list = ls())", "r"), [Kind::Destroys]);
        assert_eq!(kinds("q(save = \"no\")", "r"), [Kind::Destroys]);
        assert_eq!(kinds("DBI::dbExecute(con, \"DELETE FROM t\")", "r"), [Kind::Database]);
        assert_eq!(kinds("corral_sql(\"CREATE TABLE t AS SELECT 1\")", "r"), [Kind::Database]);
        // A raw string's contents are a string too.
        assert!(r_findings("x <- r\"(C:\\path\\system(x))\"").is_empty());
    }

    #[test]
    fn everyday_python_runs_without_asking() {
        for code in [
            "import pandas as pd\ndf = pd.read_csv('data/sales.csv')\ndf.groupby('region').amount.sum()",
            "df = df.rename(columns={'a': 'b'})\ns = s.str.replace('x', 'y')\nitems.remove(3)",
            "with open('data.txt') as f:\n    rows = f.readlines()",
            "print(df.to_markdown())\njson.dumps(d)",
            "import os\npath = os.path.join(base, 'x.csv')",
            "fig, ax = plt.subplots(); ax.plot(x, y)  # then fig.savefig('a.png')",
            "title = \"Delete the outliers first\"",
        ] {
            assert!(python_findings(code).is_empty(), "{code}: {:?}", python_findings(code));
        }
    }

    #[test]
    fn risky_python_asks() {
        assert_eq!(kinds("df.to_csv('out.csv')", "python"), [Kind::Files]);
        assert_eq!(kinds("fig.savefig('a.png')", "python"), [Kind::Files]);
        assert_eq!(kinds("with open('out.txt', 'w') as f:\n    f.write(s)", "python"), [Kind::Files]);
        assert_eq!(kinds("open(p, mode='a')", "python"), [Kind::Files]);
        assert_eq!(kinds("shutil.rmtree('build')", "python"), [Kind::Deletes]);
        assert_eq!(kinds("shutil.copy('a.csv', 'b.csv')", "python"), [Kind::Files]);
        assert_eq!(kinds("subprocess.run(['ls'])", "python"), [Kind::System]);
        assert_eq!(kinds("os.system('ls')", "python"), [Kind::System]);
        assert_eq!(kinds("!ls -la", "python"), [Kind::System]);
        assert_eq!(kinds("%pip install glue", "python"), [Kind::Packages]);
        assert_eq!(kinds("requests.get(u)", "python"), [Kind::Network]);
        assert_eq!(kinds("pd.read_csv(\"https://example.org/a.csv\")", "python"), [Kind::Network]);
        assert_eq!(kinds("os.chdir('/tmp')", "python"), [Kind::Environment]);
        assert_eq!(kinds("os.environ['X'] = '1'", "python"), [Kind::Environment]);
        assert_eq!(kinds("exec(code)", "python"), [Kind::Dynamic]);
        assert_eq!(kinds("getattr(os, 'remove')(p)", "python"), [Kind::Dynamic]);
        assert_eq!(kinds("del df", "python"), [Kind::Destroys]);
        assert_eq!(kinds("df.to_sql('t', con)", "python"), [Kind::Database]);
        assert_eq!(kinds("duckdb.sql(\"DROP TABLE t\")", "python"), [Kind::Database]);
    }

    #[test]
    fn sql_asks_for_anything_but_a_query() {
        for q in ["SELECT * FROM sales", "with t as (select 1) select * from t", "FROM sales LIMIT 5", "SUMMARIZE sales",
                  "DESCRIBE sales", "select 'DROP TABLE x' as s", "-- DELETE FROM t\nSELECT 1"] {
            assert!(sql_findings(q).is_empty(), "{q}: {:?}", sql_findings(q));
        }
        for (q, word) in [("CREATE TABLE t AS SELECT 1", "CREATE"), ("drop table t", "DROP"), ("DELETE FROM t", "DELETE"),
                          ("COPY t TO 'out.csv'", "COPY"), ("INSTALL httpfs", "INSTALL"), ("SET threads = 2", "SET"),
                          ("WITH x AS (SELECT 1) INSERT INTO t SELECT * FROM x", "INSERT"), ("SELECT 1; DROP TABLE t", "DROP")] {
            assert_eq!(sql_findings(q), vec![(Kind::Database, word.to_string())], "{q}");
        }
        assert_eq!(kinds("SELECT * FROM read_csv('https://example.org/a.csv')", "sql"), [Kind::Network]);
    }

    #[test]
    fn secrets_exports_and_bias_ask() {
        assert_eq!(kinds("key <- Sys.getenv(\"OPENAI_API_KEY\")", "r"), [Kind::Secrets]);
        assert_eq!(kinds("print(Sys.getenv())", "r"), [Kind::Secrets]);
        assert_eq!(kinds("readLines(\"~/.aws/credentials\")", "r"), [Kind::Secrets]);
        assert_eq!(kinds("token = os.environ.get('GITHUB_TOKEN')", "python"), [Kind::Secrets]);
        assert_eq!(kinds("print(os.environ)", "python"), [Kind::Secrets]);
        assert_eq!(kinds("keyring.get_password('db', 'me')", "python"), [Kind::Secrets]);
        assert_eq!(kinds("clipr::write_clip(df)", "r"), [Kind::Exports]);
        assert_eq!(kinds("df.to_clipboard()", "python"), [Kind::Exports]);
        assert_eq!(kinds("blastula::smtp_send(msg, to = 'a@b.c')", "r"), [Kind::Exports]);
        assert_eq!(kinds("df <- na.omit(df)", "r"), [Kind::Bias]);
        assert_eq!(kinds("df <- tidyr::drop_na(df)", "r"), [Kind::Bias]);
        assert_eq!(kinds("imp <- mice::mice(df)", "r"), [Kind::Bias]);
        assert_eq!(kinds("rec <- recipe(y ~ ., d) |> step_impute_mean(all_numeric())", "r"), [Kind::Bias]);
        assert_eq!(kinds("df = df.dropna()", "python"), [Kind::Bias]);
        assert_eq!(kinds("df['x'] = df['x'].fillna(0)", "python"), [Kind::Bias]);
        assert_eq!(kinds("X2, y2 = SMOTE().fit_resample(X, y)", "python"), [Kind::Bias]);
        assert_eq!(kinds("SELECT * FROM sales USING SAMPLE 10%", "sql"), [Kind::Bias]);
        // Kept over several lines, or in place: still asks.
        assert_eq!(kinds("clean <- sales |>\n  drop_na(amount) |>\n  mutate(x = 1)", "r"), [Kind::Bias]);
        assert_eq!(kinds("df.dropna(inplace=True)", "python"), [Kind::Bias]);
        assert_eq!(kinds("df = (df\n      .dropna()\n      .reset_index())", "python"), [Kind::Bias]);
        // Only looking: no question.
        assert!(r_findings("head(drop_na(sales))\nsales |> slice_sample(n = 5)\nnrow(na.omit(df))").is_empty());
        assert!(python_findings("df.sample(5)\nprint(df.dropna().shape)").is_empty());
        // Not these: an environment variable that isn't a secret, a filter, a column named sample.
        assert!(r_findings("home <- Sys.getenv(\"HOME\")\nd <- filter(d, age > 18)\nd$sample_id").is_empty());
        assert!(python_findings("lang = os.environ.get('LANG')\nd = d[d.age > 18]").is_empty());
    }

    #[test]
    fn reasons_say_what_and_why() {
        let r = reasons("write.csv(a, 'a.csv'); write.csv(b, 'b.csv'); system('ls')", "r");
        assert_eq!(r.len(), 2, "{r:?}");
        assert_eq!((r[0].kind, r[1].kind), ("files", "system"));
        assert!(r[0].text.ends_with(": write.csv"), "{r:?}");
        assert!(r[1].text.ends_with(": system"), "{r:?}");
        assert!(reasons("summary(fit)", "r").is_empty());
    }

    #[test]
    fn review_cases_ask_only_when_they_should() {
        // Ending a transaction makes changes permanent or throws them away; starting one doesn't.
        assert_eq!(kinds("COMMIT", "sql"), [Kind::Database]);
        assert_eq!(kinds("ROLLBACK;", "sql"), [Kind::Database]);
        assert!(kinds("BEGIN", "sql").is_empty());
        // A ; inside a quoted name is part of the name; a second statement still counts.
        assert!(kinds("SELECT 1 AS \"total; net\"", "sql").is_empty());
        assert_eq!(kinds("SELECT 1; DROP TABLE t", "sql"), [Kind::Database]);
        // open(): the mode decides, not the file's name.
        assert!(kinds("f = open('a', 'r')", "python").is_empty());
        assert!(kinds("f = open('w', encoding='utf-8')", "python").is_empty());
        assert_eq!(kinds("f = open('a.txt', 'w')", "python"), [Kind::Files]);
        assert_eq!(kinds("f = open(p, mode='a')", "python"), [Kind::Files]);
        // Calls that start a program: R's pipe() and file("|…"), Python's asyncio, pty, exec and spawn.
        assert_eq!(kinds("lines <- readLines(pipe(\"whoami\"))", "r"), [Kind::System]);
        assert_eq!(kinds("con <- file(\"| sort notes.txt\")", "r"), [Kind::System]);
        assert_eq!(kinds("con <- file(description = \"|ls\")", "r"), [Kind::System]);
        assert!(kinds("con <- file(\"data.csv\")", "r").is_empty());
        assert!(kinds("x <- read.csv(file(\"data.csv\"), sep = \"|\")", "r").is_empty());
        assert_eq!(kinds("import asyncio\np = await asyncio.create_subprocess_shell('ls')", "python"), [Kind::System]);
        assert_eq!(kinds("from asyncio import create_subprocess_exec as run\np = await run('ls')", "python"), [Kind::System]);
        assert_eq!(kinds("import pty\npty.spawn('/bin/sh')", "python"), [Kind::System]);
        assert_eq!(kinds("import os\nos.execvp('sh', ['sh'])", "python"), [Kind::System]);
        assert_eq!(kinds("import os\nos.spawnlp(os.P_WAIT, 'ls', 'ls')", "python"), [Kind::System]);
        // A key's name written in one word, as R's and Python's own patterns read it.
        assert_eq!(kinds("k <- Sys.getenv(\"PRIVATEKEY\")", "r"), [Kind::Secrets]);
        assert_eq!(kinds("import os\nk = os.environ['AWS_ACCESS.KEY']", "python"), [Kind::Secrets]);
        // mice imputes, called with or without its package, when the result is kept.
        assert_eq!(kinds("library(mice)\nimp <- mice(df)", "r"), [Kind::Bias]);
        assert_eq!(kinds("imp <- mice::mice(df)", "r"), [Kind::Bias]);
        // cat with a tab before its parenthesis.
        assert_eq!(kinds("cat\t(x, file = 'log.txt')", "r"), [Kind::Files]);
        // Keeping a count or a summary isn't keeping the dropped rows.
        assert!(kinds("n <- nrow(na.omit(df))", "r").is_empty());
        assert!(kinds("s <- summary(tidyr::drop_na(df))", "r").is_empty());
        assert!(kinds("n <- df %>% drop_na() %>% nrow()", "r").is_empty());
        assert!(kinds("n = len(df.dropna())", "python").is_empty());
        assert!(kinds("rows = df.dropna().shape[0]", "python").is_empty());
        assert_eq!(kinds("df <- na.omit(df)", "r"), [Kind::Bias]);
        assert_eq!(kinds("df2 <- df %>% drop_na()", "r"), [Kind::Bias]);
        assert_eq!(kinds("df = df.dropna()", "python"), [Kind::Bias]);
        // inplace=True on another line inside the call still keeps the result.
        assert_eq!(kinds("df.dropna(\n    inplace=\n    True)", "python"), [Kind::Bias]);
        // to_csv without a destination returns text; with one, it writes.
        assert!(kinds("s = df.to_csv(index=False)", "python").is_empty());
        assert_eq!(kinds("df.to_csv('out.csv', index=False)", "python"), [Kind::Files]);
        assert_eq!(kinds("df.to_csv(path_or_buf=p)", "python"), [Kind::Files]);
        // to_json like to_csv; print and head give back rows, so keeping them asks.
        assert!(kinds("s = df.to_json()", "python").is_empty());
        assert_eq!(kinds("df.to_json('out.json')", "python"), [Kind::Files]);
        assert_eq!(kinds("cleaned <- print(na.omit(df))", "r"), [Kind::Bias]);
        assert_eq!(kinds("top <- head(drop_na(df), 1000)", "r"), [Kind::Bias]);
        assert!(kinds("print(na.omit(df))", "r").is_empty());
        // A SQL sample kept from R asks; a plain query kept doesn't.
        assert_eq!(kinds("sampled <- corral_sql(\"SELECT * FROM sales USING SAMPLE 10%\")", "r"), [Kind::Bias]);
        assert!(kinds("rows <- corral_sql(\"SELECT * FROM sales\")", "r").is_empty());
        // The query of the call decides, not another string; Python's corral_sql keeps its result.
        assert!(kinds("rows <- corral_sql(\"SELECT * FROM sales\"); note <- \"USING SAMPLE in the demo\"", "r").is_empty());
        assert_eq!(kinds("corral_sql(\"SELECT * FROM sales TABLESAMPLE 5%\")", "python"), [Kind::Bias]);
        assert!(kinds("corral_sql(\"SELECT * FROM sales\")", "python").is_empty());
        // None as the destination returns text; a tuple keeps the dropped rows.
        assert!(kinds("s = df.to_csv(None)", "python").is_empty());
        assert!(kinds("s = df.to_json(path_or_buf=None)", "python").is_empty());
        assert_eq!(kinds("saved = df.dropna(), df.sum()", "python"), [Kind::Bias]);
        assert!(kinds("total = df.dropna().sum()", "python").is_empty());
        // A lone colon ends a name; DBI's query is its second argument; an assignment
        // a line above the call still keeps it; a tab before = still names the file.
        assert_eq!(kinds("if ok: os.chdir('..')", "python"), [Kind::Environment]);
        assert_eq!(kinds("s <- dbGetQuery(con, \"SELECT * FROM t USING SAMPLE 10%\")", "r"), [Kind::Bias]);
        assert_eq!(kinds("s <- DBI::dbGetQuery(con, statement = \"SELECT * FROM t TABLESAMPLE 5%\")", "r"), [Kind::Bias]);
        assert!(kinds("s <- dbGetQuery(con, \"SELECT * FROM t\")", "r").is_empty());
        assert_eq!(kinds("sampled <-\n  corral_sql(\"SELECT * FROM t USING SAMPLE 1%\")", "r"), [Kind::Bias]);
        assert_eq!(kinds("df.to_csv(path_or_buf\t= 'out.csv')", "python"), [Kind::Files]);
        // Imported names and aliases are read as what they are.
        assert_eq!(kinds("from os import remove\nremove('report.csv')", "python"), [Kind::Deletes]);
        assert_eq!(kinds("import os as o\no.remove('a.csv')", "python"), [Kind::Deletes]);
        assert_eq!(kinds("from shutil import rmtree as rt\nrt('build')", "python"), [Kind::Deletes]);
        assert_eq!(kinds("from os import *\nremove('a.csv')", "python"), [Kind::Deletes]);
        assert_eq!(kinds("import subprocess as sp\nsp.run(['ls'])", "python"), [Kind::System]);
        assert_eq!(kinds("from subprocess import run\nrun(['ls'])", "python"), [Kind::System]);
        assert_eq!(kinds("from requests import get\nr = get(url)", "python"), [Kind::Network]);
        assert_eq!(kinds("from os import (\n    chdir,\n)\nchdir('..')", "python"), [Kind::Environment]);
        // A continued import line; os.environ through a star; an import doesn't change an
        // earlier call; names the list knows bare keep counting when imported.
        assert_eq!(kinds("from os import \\\n    remove\nremove(p)", "python"), [Kind::Deletes]);
        assert_eq!(kinds("from os import *\nenviron.clear()", "python"), [Kind::Environment]);
        assert_eq!(kinds("import os\nos.remove(p)\nimport pathlib as os", "python"), [Kind::Deletes]);
        assert_eq!(kinds("from sqlalchemy import create_engine\ne = create_engine(url)", "python"), [Kind::Database]);
        assert_eq!(kinds("from sqlalchemy import create_engine as ce\ne = ce(url)", "python"), [Kind::Database]);
        assert_eq!(kinds("from builtins import exec\nexec(src)", "python"), [Kind::Dynamic]);
        // An import continued right after its keyword is still an import.
        assert_eq!(kinds("import\\\n os as o\no.remove(p)", "python"), [Kind::Deletes]);
        assert!(kinds("imported = 1\nfrom_x = 2", "python").is_empty());
        // A tab in an import is still an import, and the imports after it keep their places.
        assert_eq!(kinds("from os import\tremove\nimport os as o\no.remove(p)", "python"), [Kind::Deletes]);
        // A plain import binds the real module again; re.compile is not compile().
        assert_eq!(kinds("import pathlib as subprocess\nimport subprocess\nsubprocess.run(cmd)", "python"), [Kind::System]);
        assert!(kinds("import re\npattern = re.compile('abc')", "python").is_empty());
        assert!(kinds("from re import compile\np = compile('a')", "python").is_empty());
        assert_eq!(kinds("p = compile(src, 'x', 'exec')", "python"), [Kind::Dynamic]);
        // Importing alone runs nothing; everyday imports stay quiet.
        assert!(kinds("from shutil import rmtree\nfrom os import path\np = path.join('a', 'b')", "python").is_empty());
        assert!(kinds("import pandas as pd\nfrom pandas import read_csv\ndf = read_csv('a.csv')\nx = pd.DataFrame()", "python").is_empty());
        // A function kept to call later counts, as in R; code written to hide one doesn't.
        assert_eq!(kinds("f = os.remove\nf('a.csv')", "python"), [Kind::Deletes]);
        assert!(kinds("os.__dict__['remove']('a.csv')", "python").is_empty());
        // A block comment between words keeps them apart.
        assert!(kinds("SELECT/* note */1", "sql").is_empty());
        // TABLESAMPLE as a keyword, not inside a column's name.
        assert!(kinds("SELECT tablesample_rate FROM sales", "sql").is_empty());
        assert_eq!(kinds("SELECT * FROM sales TABLESAMPLE 10%", "sql"), [Kind::Bias]);
    }

    /// What reading a request costs in the balanced profile, by its length, R and Python:
    ///   cargo test --release --bins -- --ignored --nocapture reasons_cost_report
    #[test]
    #[ignore]
    fn reasons_cost_report() {
        let r = "d <- read.csv('data/sales.csv')\nm <- aggregate(amount ~ region, d, sum)\nf <- lm(amount ~ region + month, d)\nprint(summary(f)$r.squared) # a comment\nggplot(d, aes(month, amount)) + geom_line()\n";
        let py = "import pandas as pd\nd = pd.read_csv('data/sales.csv')\nm = d.groupby('region')['amount'].sum()\nprint(m.head())  # a comment\nfrom os import path\n";
        for (lang, block) in [("r", r), ("python", py)] {
            for lines in [10usize, 100, 1000, 5000] {
                let code = block.repeat(lines / 5);
                let runs = if lines >= 1000 { 5 } else { 50 };
                let start = std::time::Instant::now();
                for _ in 0..runs {
                    std::hint::black_box(reasons(&code, lang));
                }
                let each = start.elapsed().as_secs_f64() * 1000.0 / runs as f64;
                println!("{lang:<6} {lines:>5} lines: {each:.3} ms");
            }
        }
    }

    #[test]
    fn deleting_is_not_writing() {
        assert_eq!(kinds("file.remove('a.csv')", "r"), [Kind::Deletes]);
        assert_eq!(kinds("fs::dir_delete('out')", "r"), [Kind::Deletes]);
        assert_eq!(kinds("file.rename('a.csv', 'b.csv')", "r"), [Kind::Files]);
        assert_eq!(kinds("os.remove('a.csv')", "python"), [Kind::Deletes]);
        assert_eq!(kinds("Path('a.csv').unlink()", "python"), [Kind::Deletes]);
        assert_eq!(kinds("Path('out').mkdir()", "python"), [Kind::Files]);
    }

    #[test]
    fn only_writing_files_can_be_allowed_for_a_session() {
        let allowed: Vec<&str> = ["files", "deletes", "system", "network", "packages", "environment", "database", "secrets",
                                  "exports", "dynamic", "destroys", "bias"].into_iter().filter(|k| allowable(k).is_some()).collect();
        assert_eq!(allowed, ["files"]);
        assert_eq!(reasons("install.packages('dplyr')", "r")[0].kind, "packages");
    }
}
