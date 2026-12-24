//! The terminal for a full-screen viewer: alternate screen, keys one at a
//! time, mouse, size. Straight to the C library (termios, poll), no crates.

use std::fs::File;
use std::io::{Read, Write};
use std::mem::ManuallyDrop;
use std::os::fd::FromRawFd;

// termios, as each system's C headers lay it out: Linux (glibc and musl) with 32-bit
// flags and a line discipline byte, macOS with `unsigned long` flags and 20 control
// characters. A wrong layout would have tcgetattr write past the struct.
#[cfg(target_os = "linux")]
mod sys {
    pub type Flag = u32;
    pub type NFds = u64;
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Termios {
        pub c_iflag: Flag,
        pub c_oflag: Flag,
        pub c_cflag: Flag,
        pub c_lflag: Flag,
        pub c_line: u8,
        pub c_cc: [u8; 32],
        pub c_ispeed: u32,
        pub c_ospeed: u32,
    }
    pub const ICANON: Flag = 0o2;
    pub const ECHO: Flag = 0o10;
    pub const ISIG: Flag = 0o1;
    pub const IEXTEN: Flag = 0o100000;
    pub const IXON: Flag = 0o2000;
    pub const ICRNL: Flag = 0o400;
    pub const VTIME: usize = 5;
    pub const VMIN: usize = 6;
    pub const TIOCGWINSZ: u64 = 0x5413;
}

#[cfg(target_os = "macos")]
mod sys {
    pub type Flag = u64;
    pub type NFds = u32;
    #[repr(C)]
    #[derive(Clone, Copy)]
    pub struct Termios {
        pub c_iflag: Flag,
        pub c_oflag: Flag,
        pub c_cflag: Flag,
        pub c_lflag: Flag,
        pub c_cc: [u8; 20],
        pub c_ispeed: u64,
        pub c_ospeed: u64,
    }
    pub const ICANON: Flag = 0x100;
    pub const ECHO: Flag = 0x8;
    pub const ISIG: Flag = 0x80;
    pub const IEXTEN: Flag = 0x400;
    pub const IXON: Flag = 0x200;
    pub const ICRNL: Flag = 0x100;
    pub const VTIME: usize = 17;
    pub const VMIN: usize = 16;
    pub const TIOCGWINSZ: u64 = 0x4008_7468;
}

use sys::*;

#[repr(C)]
struct PollFd {
    fd: i32,
    events: i16,
    revents: i16,
}

#[repr(C)]
#[derive(Default)]
struct Winsize {
    rows: u16,
    cols: u16,
    xpixel: u16,
    ypixel: u16,
}

extern "C" {
    fn tcgetattr(fd: i32, t: *mut Termios) -> i32;
    fn tcsetattr(fd: i32, action: i32, t: *const Termios) -> i32;
    fn ioctl(fd: i32, request: u64, ...) -> i32;
    fn poll(fds: *mut PollFd, n: NFds, timeout: i32) -> i32;
    fn tcflush(fd: i32, queue: i32) -> i32;
}

const TCSADRAIN: i32 = 1;
const POLLIN: i16 = 1;
/// What was typed and nobody read yet.
const TCIFLUSH: i32 = if cfg!(target_os = "macos") { 1 } else { 0 };

/// Forget what was typed so far: a question asked now is answered by a key pressed now.
pub fn forget_typed() {
    // SAFETY: a plain call on stdin; on anything but a terminal it fails, and that is all.
    unsafe { tcflush(0, TCIFLUSH) };
}

/// The settings of the terminal on `fd`, or None when it isn't one.
fn get(fd: i32) -> Option<Termios> {
    // SAFETY: an all-zero termios is a valid value of this plain C struct.
    let mut t: Termios = unsafe { std::mem::zeroed() };
    // SAFETY: tcgetattr fills a struct laid out as this system's headers say (mod sys).
    (unsafe { tcgetattr(fd, &mut t) } == 0).then_some(t)
}

fn set(fd: i32, t: &Termios) {
    // SAFETY: a struct tcgetattr filled, with some flags changed.
    unsafe { tcsetattr(fd, TCSADRAIN, t) };
}

/// Keys one at a time, without echo (`plain_keys`: Ctrl+C, Ctrl+Z and Ctrl+S too).
fn keys_mode(mut t: Termios, plain_keys: bool) -> Termios {
    t.c_lflag &= !(ICANON | ECHO);
    if plain_keys {
        t.c_lflag &= !(ISIG | IEXTEN);
        t.c_iflag &= !(IXON | ICRNL);
    }
    t.c_cc[VMIN] = 1;
    t.c_cc[VTIME] = 0;
    t
}

fn winsize(fd: i32) -> Option<Winsize> {
    let mut ws = Winsize::default();
    // SAFETY: TIOCGWINSZ fills a winsize struct.
    (unsafe { ioctl(fd, TIOCGWINSZ, &mut ws as *mut Winsize) } == 0).then_some(ws)
}

pub struct Screen {
    saved: Termios,
    mouse: bool,
    pending: std::cell::RefCell<std::collections::VecDeque<String>>,
}

pub fn out(s: &str) {
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(s.as_bytes());
    let _ = stdout.flush();
}

impl Screen {
    pub fn enter(mouse: bool) -> Option<Screen> {
        let saved = get(0)?;
        set(0, &keys_mode(saved, false));
        out(&format!("\x1b[?1049h\x1b[?25l{}", if mouse { "\x1b[?1000h\x1b[?1006h" } else { "" }));
        Some(Screen { saved, mouse, pending: Default::default() })
    }

    pub fn size(&self) -> (usize, usize) {
        size()
    }

    /// Is there input waiting (queued keys, or bytes on the terminal)?
    pub fn has_input(&self) -> bool {
        if !self.pending.borrow().is_empty() {
            return true;
        }
        let mut fds = PollFd { fd: 0, events: POLLIN, revents: 0 };
        // SAFETY: one pollfd for stdin, no wait.
        unsafe { poll(&mut fds, 1, 0) > 0 }
    }

    /// The next key, or None after `timeout_ms`. Mouse clicks come as "mouse:b:x:y".
    /// One read can hold several keys (key repeat, pasted text): they are queued.
    pub fn key(&self, timeout_ms: i32) -> Option<String> {
        if let Some(k) = self.pending.borrow_mut().pop_front() {
            return Some(k);
        }
        let mut fds = PollFd { fd: 0, events: POLLIN, revents: 0 };
        // SAFETY: one pollfd for stdin.
        if unsafe { poll(&mut fds, 1, timeout_ms) } <= 0 {
            return None;
        }
        // Read the terminal directly: Stdin's buffer could keep keys that poll() no longer sees.
        // SAFETY: fd 0 stays open; ManuallyDrop keeps File from closing it.
        let mut tty = ManuallyDrop::new(unsafe { File::from_raw_fd(0) });
        let mut buf = [0u8; 4096];
        let n = match tty.read(&mut buf) {
            Ok(n) if n > 0 => n,
            _ => return Some("quit".into()),
        };
        let mut raw = buf[..n].to_vec();
        // A burst can end in the middle of an escape sequence (a mouse report cut
        // in two): wait a moment for the rest instead of reading the pieces as keys.
        for _ in 0..10 {
            if !incomplete_tail(&raw) {
                break;
            }
            let mut fds = PollFd { fd: 0, events: POLLIN, revents: 0 };
            // SAFETY: one pollfd for stdin.
            if unsafe { poll(&mut fds, 1, 30) } <= 0 {
                break;
            }
            match tty.read(&mut buf) {
                Ok(n) if n > 0 => raw.extend_from_slice(&buf[..n]),
                _ => break,
            }
        }
        let data = String::from_utf8_lossy(&raw).to_string();
        let mut pending = self.pending.borrow_mut();
        pending.extend(tokens(&data).into_iter().map(|t| name(&t)).filter(|k| !k.is_empty()));
        Some(pending.pop_front().unwrap_or_default())
    }
}

/// Does the input end inside an escape sequence (ESC, ESC [ params, ESC [ < mouse, ESC O)?
fn incomplete_tail(raw: &[u8]) -> bool {
    let Some(start) = raw.iter().rposition(|&b| b == 0x1b) else { return false };
    let seq = &raw[start..];
    match seq.get(1) {
        None => true, // a lone ESC may be the Esc key, or the start of a sequence: wait briefly
        Some(b'[') => {
            if seq.get(2) == Some(&b'<') {
                !seq[3..].iter().any(|&b| b == b'M' || b == b'm')
            } else {
                !seq[2..].iter().any(|&b| (b'@'..=b'~').contains(&b))
            }
        }
        Some(b'O') => seq.len() < 3,
        _ => false,
    }
}

/// Split raw input into keys: escape sequences, mouse reports, single characters.
fn tokens(data: &str) -> Vec<String> {
    let chars: Vec<char> = data.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '\x1b' && i + 1 < chars.len() && chars[i + 1] == '[' {
            let mut j = i + 2;
            if j < chars.len() && chars[j] == '<' {
                while j < chars.len() && chars[j] != 'M' && chars[j] != 'm' {
                    j += 1;
                }
            } else {
                while j < chars.len() && !('@'..='~').contains(&chars[j]) {
                    j += 1;
                }
            }
            let end = (j + 1).min(chars.len());
            out.push(chars[i..end].iter().collect());
            i = end;
        } else if chars[i] == '\x1b' && i + 2 < chars.len() && chars[i + 1] == 'O' {
            out.push(chars[i..i + 3].iter().collect());
            i += 3;
        } else if chars[i] == '\x1b' && i + 1 < chars.len() && !matches!(chars[i + 1], '[' | 'O' | '\x1b') && !chars[i + 1].is_control() {
            // ESC and a key in the same read: Alt+key.
            out.push(chars[i..i + 2].iter().collect());
            i += 2;
        } else {
            out.push(chars[i].to_string());
            i += 1;
        }
    }
    out
}

/// A key's name ("up", "enter", "mouse:0:12:3", or the character itself).
fn name(t: &str) -> String {
    if let Some(rest) = t.strip_prefix("\x1b[<") {
        // SGR mouse: ESC [ < button ; x ; y M (press) or m (release)
        if let Some(nums) = rest.strip_suffix('M') {
            let nums: Vec<&str> = nums.split(';').collect();
            if nums.len() == 3 {
                return format!("mouse:{}:{}:{}", nums[0], nums[1], nums[2]);
            }
        }
        return String::new();
    }
    let named = match t {
        "\x1b[A" | "\x1bOA" => "up",
        "\x1b[B" | "\x1bOB" => "down",
        "\x1b[C" | "\x1bOC" => "right",
        "\x1b[D" | "\x1bOD" => "left",
        "\x1b[H" | "\x1bOH" | "\x1b[1~" => "home",
        "\x1b[F" | "\x1bOF" | "\x1b[4~" => "end",
        "\x1b[5~" => "pgup",
        "\x1b[6~" => "pgdn",
        "\x1b[Z" => "backtab",
        "\r" | "\n" => "enter",
        "\x1b" => "esc",
        "\x7f" | "\x08" => "backspace",
        "\x03" => "quit",
        // Ctrl+O: not Ctrl+M, which terminals send as Enter.
        "\x0f" => "ctrl+o",
        "\x1bOP" | "\x1b[11~" => "f1",
        "\x1bOQ" | "\x1b[12~" => "f2",
        "\x1bOR" | "\x1b[13~" => "f3",
        "\x1bOS" | "\x1b[14~" => "f4",
        "\x1b[15~" => "f5",
        "\x1b[17~" => "f6",
        "\x1b[18~" => "f7",
        "\x1b[19~" => "f8",
        "\x1b[20~" => "f9",
        "\x1b[21~" => "f10",
        "\x1b[23~" => "f11",
        "\x1b[24~" => "f12",
        _ => "",
    };
    if !named.is_empty() {
        named.to_string()
    } else if let Some(k) = t.strip_prefix('\x1b').filter(|k| k.chars().count() == 1) {
        format!("alt+{k}")
    } else if t.chars().count() == 1 {
        t.to_string()
    } else {
        String::new()
    }
}

/// A console's line-editing mode: keys one by one, no echo, and Ctrl+C, Ctrl+Z
/// and Ctrl+S as plain keys (the console interrupts the kernel itself). Output
/// processing stays on, so "\n" still starts a new line.
pub struct Raw {
    saved: Termios,
}

impl Raw {
    pub fn enter() -> Option<Raw> {
        let saved = get(0)?;
        set(0, &keys_mode(saved, true));
        Some(Raw { saved })
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        // Restore the settings read in enter().
        set(0, &self.saved);
    }
}

/// Columns and rows of the terminal on stdout.
pub fn size() -> (usize, usize) {
    match winsize(1) {
        Some(ws) if ws.cols > 0 => (ws.cols as usize, ws.rows as usize),
        _ => (80, 24),
    }
}

/// Width and height of the terminal in pixels, when the terminal reports them (else 0, 0).
pub fn pixels() -> (usize, usize) {
    winsize(1).map(|ws| (ws.xpixel as usize, ws.ypixel as usize)).unwrap_or((0, 0))
}

impl Drop for Screen {
    fn drop(&mut self) {
        out(&format!("{}\x1b[0m\x1b[2J\x1b[?25h\x1b[?1049l", if self.mouse { "\x1b[?1006l\x1b[?1000l" } else { "" }));
        // Restore the settings read in enter().
        set(0, &self.saved);
    }
}

/// Cut to `width` characters, with an ellipsis.
pub fn clip(s: &str, width: usize) -> String {
    let n = s.chars().count();
    if n <= width {
        s.to_string()
    } else if width == 0 {
        String::new()
    } else {
        let mut t: String = s.chars().take(width - 1).collect();
        t.push('…');
        t
    }
}

/// Cut to `room` columns, with an ellipsis: `clip` for text that can have characters of two
/// columns, such as a file's name in Chinese.
pub fn clip_cells(s: &str, room: usize) -> String {
    if cells(s) <= room {
        return s.to_string();
    }
    let mut t = String::new();
    let mut left = room.saturating_sub(1);
    for (piece, w) in clusters(s) {
        if w > left {
            break;
        }
        left -= w;
        t.push_str(piece);
    }
    if room > 0 {
        t.push('…');
    }
    t
}

pub fn width(s: &str) -> usize {
    s.chars().count()
}

/// The columns `s` takes in a terminal, where a character of CJK, kana or Hangul takes two
/// (term::width counts characters, one each).
pub fn cells(s: &str) -> usize {
    clusters(s).map(|(_, w)| w).sum()
}

/// `s` in the pieces a terminal draws as one, each with the columns it takes: a character
/// with the marks after it (U+0303 over an n, U+FE0F after a heart), which draw on it, so
/// a row cut between pieces never leaves a mark on its own. U+FE0F asks for the character
/// as a picture: a heart with it takes two columns, as a wide emoji does without it.
pub fn clusters(s: &str) -> impl Iterator<Item = (&str, usize)> {
    let mut rest = s;
    std::iter::from_fn(move || {
        let mut chars = rest.char_indices();
        let (_, first) = chars.next()?;
        let end = chars.find(|&(_, c)| char_cells(c) > 0).map_or(rest.len(), |(i, _)| i);
        let (piece, after) = rest.split_at(end);
        rest = after;
        let base = char_cells(first);
        Some((piece, if base == 1 && piece.contains('\u{FE0F}') { 2 } else { base }))
    })
}

/// The columns one character takes: two for Unicode's wide and fullwidth ones (East Asian
/// Width W and F: CJK ideographs, kana, Hangul, fullwidth forms, emoji shown as pictures,
/// whose blocks count whole), none for a combining mark or a variation selector, which
/// draw on the character before them (clusters counts what U+FE0F does to it), and one for
/// the rest. A count over the terminal's only wraps a row early; one under it would pass
/// the edge.
fn char_cells(c: char) -> usize {
    match c as u32 {
        0x0300..=0x036F | 0x0483..=0x0489 | 0x0591..=0x05BD | 0x0610..=0x061A | 0x064B..=0x065F
        | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0x3099..=0x309A
        | 0xFE00..=0xFE0F | 0xFE20..=0xFE2F => 0,
        0x1100..=0x115F | 0x231A..=0x231B | 0x2329..=0x232A | 0x23E9..=0x23EC | 0x23F0 | 0x23F3
        | 0x25FD..=0x25FE | 0x2614..=0x2615 | 0x2648..=0x2653 | 0x267F | 0x2693 | 0x26A1
        | 0x26AA..=0x26AB | 0x26BD..=0x26BE | 0x26C4..=0x26C5 | 0x26CE | 0x26D4 | 0x26EA
        | 0x26F2..=0x26F3 | 0x26F5 | 0x26FA | 0x26FD | 0x2705 | 0x270A..=0x270B | 0x2728 | 0x274C
        | 0x274E | 0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27B0 | 0x27BF | 0x2B1B..=0x2B1C
        | 0x2B50 | 0x2B55
        | 0x2E80..=0x303E | 0x3041..=0x3247 | 0x3250..=0x4DBF | 0x4E00..=0xA4CF | 0xA960..=0xA97F
        | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE10..=0xFE19 | 0xFE30..=0xFE6F | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x16FE0..=0x18CFF | 0x1AFF0..=0x1B2FF | 0x1F004 | 0x1F0CF | 0x1F18E | 0x1F191..=0x1F19A
        | 0x1F200..=0x1F2FF | 0x1F300..=0x1F64F | 0x1F680..=0x1F6FF | 0x1F7E0..=0x1F7EB
        | 0x1F90C..=0x1F9FF | 0x1FA70..=0x1FAFF | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

/// Characters a terminal draws as nothing, or that reorder the text around them:
/// zero-width spaces and joiners, bidirectional controls (Trojan Source), line and
/// paragraph separators, invisible fillers, and tag characters and variation
/// selectors past U+E0000 (hidden text). Code or output may carry them unseen.
fn invisible(c: char) -> bool {
    matches!(c as u32, 0x00AD | 0x034F | 0x061C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F
        | 0x200B..=0x200F | 0x2028..=0x202E | 0x2060..=0x206F | 0x3164 | 0xFEFF | 0xFFA0
        | 0xFFF9..=0xFFFB | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

/// One line as it really is, safe to draw: control characters become their symbol
/// (ESC shows as ␛, a carriage return as ␍), invisible ones become <U+XXXX>, and a
/// tab four spaces. With `drop_color`, color and style sequences (ESC [ … m) go
/// away instead, so printed output keeps its text without hiding any. The flag
/// says whether anything was shown that the terminal would otherwise have hidden
/// or acted on.
pub fn visible(s: &str, drop_color: bool) -> (String, bool) {
    let chars: Vec<char> = s.chars().collect();
    let (mut out, mut hidden, mut i) = (String::with_capacity(s.len()), false, 0);
    while i < chars.len() {
        let c = chars[i];
        if drop_color && c == '\x1b' && chars.get(i + 1) == Some(&'[') {
            let end = (i + 2..chars.len()).find(|&j| !matches!(chars[j], '0'..='9' | ';' | ':'));
            if let Some(j) = end.filter(|&j| chars[j] == 'm') {
                i = j + 1;
                continue;
            }
        }
        match c {
            '\t' => out.push_str("    "),
            '\x7f' => { out.push('␡'); hidden = true; }
            c if (c as u32) < 0x20 => { out.push(char::from_u32(0x2400 + c as u32).unwrap_or('?')); hidden = true; }
            c if (0x80..=0x9f).contains(&(c as u32)) || invisible(c) => { out += &format!("<U+{:04X}>", c as u32); hidden = true; }
            c => out.push(c),
        }
        i += 1;
    }
    (out, hidden)
}

/// What a program printed, written to your terminal: its text and colors and the line it
/// writes over (a progress bar), and nothing else a terminal would do on its word, such as
/// clearing the screen, changing its title or filling the clipboard. The bytes can come cut
/// anywhere.
pub struct TextOnly<W: Write> {
    to: W,
    /// The sequence that began and hasn't ended, from its first byte.
    held: Vec<u8>,
}

impl<W: Write> TextOnly<W> {
    pub fn new(to: W) -> TextOnly<W> {
        TextOnly { to, held: Vec::new() }
    }

    /// One more byte: into `out` when it is to be seen.
    fn take(&mut self, b: u8, out: &mut Vec<u8>) {
        /// The longest color sequence there is any reason to write.
        const LONGEST: usize = 64;
        match self.held.as_slice() {
            [] => match b {
                // The second starts a character, which can be a control one (U+0080 to U+009F).
                0x1b | 0xc2 => self.held.push(b),
                b'\n' | b'\r' | b'\t' | 0x08 => out.push(b),
                0..=0x1f | 0x7f => {}
                _ => out.push(b),
            },
            [0xc2] => {
                self.held.clear();
                if !(0x80..=0x9f).contains(&b) {
                    out.push(0xc2);
                    self.take(b, out);
                }
            }
            // A new line ends whatever was left open, so the text after it is seen.
            _ if b == b'\n' => {
                self.held.clear();
                out.push(b);
            }
            [0x1b] if b == b'[' || matches!(b, b']' | b'P' | b'X' | b'^' | b'_' | 0x20..=0x2f) => self.held.push(b),
            [0x1b, b'[', params @ ..] => match b {
                0x40..=0x7e => {
                    let plain = params.len() <= LONGEST && params.iter().all(|p| p.is_ascii_digit() || matches!(p, b';' | b':'));
                    if plain && matches!(b, b'm' | b'K') {
                        out.extend(&self.held);
                        out.push(b);
                    }
                    self.held.clear();
                }
                _ if params.len() <= LONGEST => self.held.push(b),
                _ => {}
            },
            // Text for the terminal itself (its title, the clipboard): up to BEL, or ESC \.
            [0x1b, b']' | b'P' | b'X' | b'^' | b'_', rest @ ..] => match (rest, b) {
                (_, 0x07) | ([0x1b], b'\\') => self.held.clear(),
                (_, 0x1b) => { self.held.truncate(2); self.held.push(b) }
                _ => self.held.truncate(2),
            },
            [0x1b, _, ..] if matches!(b, 0x20..=0x2f) => {}
            _ => self.held.clear(),
        }
    }
}

impl<W: Write> Write for TextOnly<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let mut out = Vec::with_capacity(buf.len());
        for &b in buf {
            self.take(b, &mut out);
        }
        self.to.write_all(&out)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.to.flush()
    }
}

/// Cut a line into rows of `width` characters, so nothing goes past the edge.
pub fn wrap(s: &str, width: usize) -> Vec<String> {
    let chars: Vec<char> = s.chars().collect();
    if chars.is_empty() || width == 0 {
        return vec![String::new()];
    }
    chars.chunks(width).map(|c| c.iter().collect()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;
    use std::process::Command;

    #[test]
    fn a_name_is_cut_by_the_columns_it_takes() {
        assert_eq!(clip_cells("mapas.R", 7), "mapas.R");
        assert_eq!(clip_cells("mapas.R", 6), "mapas…");
        assert_eq!(clip_cells("分析報告.R", 6), "分析…");
        assert!((0..12).all(|n| cells(&clip_cells("分析報告.R", n)) <= n));
    }

    /// A script's text, colors and progress bars get to the terminal; its title, the
    /// clipboard, moving and clearing the screen don't, however the bytes come cut. What it
    /// left open hides nothing past its line.
    #[test]
    fn only_text_and_colors_get_to_the_terminal() {
        let printed = "ñandú €\t1\r2\x1b[2K\x1b[1;31mred\x1b[0m\n\
                       a\x1b[2J\x1b[H\x1b[?25lb\x1b]0;title\x07c\x1b]52;c;aG9sYQ==\x1b\\d\x1bce\x1b(Bf\u{9b}2Jg\x07\x00\x7fh\u{a0}\n\
                       \x1b]8;;https://example.org\x1b\\link\x1b]8;;\x1b\\\n\x1b]0;never closed\nseen\x1b[31";
        let seen = "ñandú €\t1\r2\x1b[2K\x1b[1;31mred\x1b[0m\nabcdef2Jgh\u{a0}\nlink\n\nseen";
        for size in [1, 2, 3, 7, 1000] {
            let mut to = Vec::new();
            let mut text = TextOnly::new(&mut to);
            for piece in printed.as_bytes().chunks(size) {
                text.write_all(piece).unwrap();
            }
            assert_eq!(String::from_utf8(to).unwrap(), seen, "in pieces of {size}");
        }
    }

    /// A new pseudo-terminal: its main side, kept open, and the terminal itself.
    fn pty() -> (File, File) {
        use std::os::unix::fs::OpenOptionsExt;
        extern "C" {
            fn posix_openpt(flags: i32) -> i32;
            fn grantpt(fd: i32) -> i32;
            fn unlockpt(fd: i32) -> i32;
            fn ptsname(fd: i32) -> *const std::ffi::c_char;
        }
        #[cfg(target_os = "linux")]
        const O_NOCTTY: i32 = 0o400;
        #[cfg(target_os = "macos")]
        const O_NOCTTY: i32 = 0x20000;
        const O_RDWR: i32 = 2;
        // SAFETY: plain C calls; ptsname's string is copied before anything else runs.
        unsafe {
            let fd = posix_openpt(O_RDWR | O_NOCTTY);
            assert!(fd >= 0, "posix_openpt failed");
            assert!(grantpt(fd) == 0 && unlockpt(fd) == 0, "grantpt/unlockpt failed");
            let name = std::ffi::CStr::from_ptr(ptsname(fd)).to_string_lossy().into_owned();
            let tty = std::fs::OpenOptions::new().read(true).write(true).custom_flags(O_NOCTTY).open(&name).unwrap();
            (File::from_raw_fd(fd), tty)
        }
    }

    /// The system's own stty, run on `tty`.
    fn stty(tty: &File, args: &[&str]) -> String {
        let out = Command::new("stty").args(args).stdin(tty.try_clone().unwrap()).output().unwrap();
        assert!(out.status.success(), "stty {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// stty -g, the settings in a form stty reads back. On macOS without PENDIN in lflag:
    /// a state bit the kernel sets itself when canonical mode comes back on (to retype
    /// pending input), not a setting.
    fn settings(tty: &File) -> String {
        let g = stty(tty, &["-g"]);
        if !cfg!(target_os = "macos") {
            return g;
        }
        const PENDIN: u64 = 0x2000_0000;
        g.trim_end().split(':').map(|f| match f.strip_prefix("lflag=").and_then(|v| u64::from_str_radix(v, 16).ok()) {
            Some(v) => format!("lflag={:x}", v & !PENDIN),
            None => f.to_string(),
        }).collect::<Vec<_>>().join(":")
    }

    fn words(text: &str) -> Vec<String> {
        text.split_whitespace().map(|w| w.trim_end_matches(';').to_string()).collect()
    }

    /// The layout and the values in `mod sys`, checked against the system's stty on a
    /// real terminal: a wrong layout or flag shows here, not as a console that echoes
    /// keys or a stack overwritten by tcgetattr.
    #[test]
    fn terminal_settings_match_the_system() {
        let (_main, tty) = pty();
        let fd = tty.as_raw_fd();
        let saved = get(fd).expect("tcgetattr on a pty");

        // Written back unchanged, nothing changes: every field is where the system has it.
        let before = settings(&tty);
        set(fd, &saved);
        assert_eq!(settings(&tty), before);

        // What the console's mode switches off reads back as off, and nothing else.
        let on = words(&stty(&tty, &["-a"]));
        for flag in ["icanon", "echo", "isig", "iexten", "ixon", "icrnl", "opost"] {
            assert!(on.iter().any(|w| w == flag), "a new terminal should have {flag}: {on:?}");
        }
        set(fd, &keys_mode(saved, true));
        let off = words(&stty(&tty, &["-a"]));
        for flag in ["-icanon", "-echo", "-isig", "-iexten", "-ixon", "-icrnl", "opost"] {
            assert!(off.iter().any(|w| w == flag), "expected {flag} after keys_mode: {off:?}");
        }
        set(fd, &saved);
        assert_eq!(settings(&tty), before);

        // VMIN and VTIME are read where stty writes them.
        stty(&tty, &["min", "5", "time", "3"]);
        let t = get(fd).unwrap();
        assert_eq!((t.c_cc[VMIN], t.c_cc[VTIME]), (5, 3));

        // TIOCGWINSZ reads the size stty sets.
        stty(&tty, &["rows", "33", "columns", "101"]);
        let ws = winsize(fd).expect("TIOCGWINSZ on a pty");
        assert_eq!((ws.cols, ws.rows), (101, 33));
    }

    #[test]
    fn alt_and_function_keys() {
        let names = |raw: &str| tokens(raw).iter().map(|t| name(t)).collect::<Vec<_>>();
        assert_eq!(names("\x1bx"), ["alt+x"]);
        assert_eq!(names("\x0f"), ["ctrl+o"]);
        assert_eq!(names("\r"), ["enter"], "Ctrl+M is Enter: a terminal sends the same byte");
        assert_eq!(names("\x1b[15~"), ["f5"]);
        assert_eq!(names("\x1bOP"), ["f1"]);
        assert_eq!(names("\x1b"), ["esc"]);
        assert_eq!(names("\x1b[Aq"), ["up", "q"]);
        assert_eq!(names("ab"), ["a", "b"]);
    }

    #[test]
    fn hidden_characters_are_shown() {
        // An escape in a comment that would erase the line and draw other code over it.
        let (s, hidden) = visible("x <- 1 # \x1b[1K\x1b[Gy <- 2", false);
        assert_eq!(s, "x <- 1 # ␛[1K␛[Gy <- 2");
        assert!(hidden);
        assert_eq!(visible("a\rb", false), ("a␍b".to_string(), true));
        assert_eq!(visible("a\u{202E}b\u{200B}c", false), ("a<U+202E>b<U+200B>c".to_string(), true));
        assert_eq!(visible("tag\u{E0041}", false), ("tag<U+E0041>".to_string(), true));
        assert_eq!(visible("a\u{85}b\x7f", false), ("a<U+0085>b␡".to_string(), true));
        // Ordinary text stays as it is: accents, ñ, an emoji with its variation selector, tabs.
        assert_eq!(visible("año <- \"café ✔\u{FE0F}\"\tx", false), ("año <- \"café ✔\u{FE0F}\"    x".to_string(), false));
    }

    #[test]
    fn printed_colors_go_away_but_other_escapes_show() {
        assert_eq!(visible("\x1b[1;31mError\x1b[0m: x", true), ("Error: x".to_string(), false));
        // Concealed text (SGR 8) loses its style, so it shows; a cursor move doesn't pass.
        assert_eq!(visible("a\x1b[8msecret\x1b[0m", true), ("asecret".to_string(), false));
        assert_eq!(visible("ok\x1b[2K\x1b[1Gfine", true), ("ok␛[2K␛[1Gfine".to_string(), true));
        // In code, even colors are shown: what runs is what you read.
        assert_eq!(visible("\x1b[31m", false), ("␛[31m".to_string(), true));
    }

    #[test]
    fn long_lines_wrap() {
        assert_eq!(wrap("abcdefg", 3), ["abc", "def", "g"]);
        assert_eq!(wrap("", 3), [""]);
        assert_eq!(wrap("añoñ", 2), ["añ", "oñ"]);
    }

    #[test]
    fn wide_characters_take_two_columns() {
        // ASCII and accented letters: one column each, as width counts them.
        for s in ["", "no document to render", "año ñandú", "Ελληνικά", "↓ 4 more below · Esc"] {
            assert_eq!(cells(s), width(s), "{s}");
        }
        // CJK, kana, Hangul, fullwidth forms and the ideographic space: two each.
        assert_eq!(cells("文書"), 4);
        assert_eq!(cells("ファイル"), 8);
        assert_eq!(cells("한국어"), 6);
        assert_eq!(cells("ＡＢ"), 4);
        assert_eq!(cells("\u{3000}"), 2);
        assert_eq!(cells("📊 ✅"), 5);
        // A combining mark draws on the character before it; asked to show as a picture,
        // a heart takes two columns, and as text one.
        assert_eq!(cells("n\u{303}"), 1);
        assert_eq!((cells("❤\u{fe0f}"), cells("❤\u{fe0e}")), (2, 1));
        // A wide emoji asked to show as a picture is two columns still, not three.
        assert_eq!((cells("✅\u{fe0f}"), cells("12345678✅\u{fe0f}")), (2, 10));
    }

    #[test]
    fn a_mark_stays_with_its_character() {
        let pieces: Vec<(&str, usize)> = clusters("n\u{303}a❤\u{fe0f}文").collect();
        assert_eq!(pieces, [("n\u{303}", 1), ("a", 1), ("❤\u{fe0f}", 2), ("文", 2)]);
        // A mark with nothing before it is a piece of its own, and takes no column.
        assert_eq!(clusters("\u{fe0f}x").collect::<Vec<_>>(), [("\u{fe0f}", 0), ("x", 1)]);
        assert_eq!(clusters("").count(), 0);
    }
}
