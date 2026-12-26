//! Unzip, for Ark's releases (published only as .zip): the central directory,
//! stored and deflated entries, CRC-32 checked. Inflate follows the classic
//! "puff" decoder (zlib's reference): fixed and dynamic Huffman blocks.

use crate::i18n::tr;
use std::path::{Component, Path};

struct Bits<'a> {
    data: &'a [u8],
    pos: usize,
    buf: u32,
    cnt: u32,
}

struct Huffman {
    count: [u16; 16],
    symbol: Vec<u16>,
}

const LBASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LEXT: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const DBASE: [u16; 30] = [1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537, 2049,
                          3073, 4097, 6145, 8193, 12289, 16385, 24577];
const DEXT: [u8; 30] = [0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13, 13];
const ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

impl Bits<'_> {
    fn bits(&mut self, need: u32) -> Result<u32, String> {
        let mut val = self.buf;
        while self.cnt < need {
            let byte = *self.data.get(self.pos).ok_or_else(|| tr("zip: the compressed data is incomplete", "zip: datos comprimidos incompletos"))?;
            self.pos += 1;
            val |= u32::from(byte) << self.cnt;
            self.cnt += 8;
        }
        self.buf = if need >= 32 { 0 } else { val >> need };
        self.cnt -= need;
        Ok(if need == 0 { 0 } else { val & ((1u32 << need) - 1) })
    }

    fn decode(&mut self, h: &Huffman) -> Result<usize, String> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..16 {
            code |= self.bits(1)? as i32;
            let count = i32::from(h.count[len]);
            if code - count < first {
                return Ok(usize::from(h.symbol[(index + (code - first)) as usize]));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(tr("zip: invalid Huffman code", "zip: código de Huffman inválido").into())
    }
}

fn huffman(lengths: &[u8]) -> Huffman {
    let mut h = Huffman { count: [0; 16], symbol: vec![0; lengths.len()] };
    for &l in lengths {
        h.count[usize::from(l)] += 1;
    }
    let mut offs = [0u16; 16];
    for len in 1..15 {
        offs[len + 1] = offs[len] + h.count[len];
    }
    for (sym, &l) in lengths.iter().enumerate() {
        if l != 0 {
            h.symbol[usize::from(offs[usize::from(l)])] = sym as u16;
            offs[usize::from(l)] += 1;
        }
    }
    h
}

fn codes(s: &mut Bits, out: &mut Vec<u8>, lencode: &Huffman, distcode: &Huffman, size: usize) -> Result<(), String> {
    loop {
        if out.len() > size {
            return Err(longer());
        }
        let sym = s.decode(lencode)?;
        if sym < 256 {
            out.push(sym as u8);
        } else if sym == 256 {
            return Ok(());
        } else {
            let i = sym - 257;
            if i >= 29 {
                return Err(tr("zip: invalid length", "zip: largo inválido").into());
            }
            let len = usize::from(LBASE[i]) + s.bits(u32::from(LEXT[i]))? as usize;
            let d = s.decode(distcode)?;
            if d >= 30 {
                return Err(tr("zip: invalid distance", "zip: distancia inválida").into());
            }
            let dist = usize::from(DBASE[d]) + s.bits(u32::from(DEXT[d]))? as usize;
            if dist > out.len() {
                return Err(tr("zip: distance out of range", "zip: distancia fuera de rango").into());
            }
            let start = out.len() - dist;
            for k in 0..len {
                let b = out[start + k];
                out.push(b);
            }
        }
    }
}

fn longer() -> String {
    tr("zip: a file holds more than it says", "zip: un archivo trae más de lo que dice").into()
}

/// `size`: what it says it holds; past that it stops, so a small file that lies can't fill
/// the memory.
pub fn inflate(data: &[u8], size: usize) -> Result<Vec<u8>, String> {
    let mut s = Bits { data, pos: 0, buf: 0, cnt: 0 };
    let mut out = Vec::with_capacity(size.min(data.len().saturating_mul(1032)));
    loop {
        let last = s.bits(1)?;
        match s.bits(2)? {
            0 => {
                // Stored: realign to a byte, then LEN and its complement.
                s.buf = 0;
                s.cnt = 0;
                let hdr = data.get(s.pos..s.pos + 4).ok_or_else(|| tr("zip: block without a header", "zip: bloque sin cabecera"))?;
                let len = usize::from(u16::from_le_bytes([hdr[0], hdr[1]]));
                if u16::from_le_bytes([hdr[2], hdr[3]]) != !(len as u16) {
                    return Err(tr("zip: invalid stored block", "zip: bloque guardado inválido").into());
                }
                s.pos += 4;
                out.extend_from_slice(data.get(s.pos..s.pos + len).ok_or_else(|| tr("zip: incomplete block", "zip: bloque incompleto"))?);
                s.pos += len;
            }
            1 => {
                let mut lengths = [0u8; 288];
                lengths[..144].fill(8);
                lengths[144..256].fill(9);
                lengths[256..280].fill(7);
                lengths[280..].fill(8);
                codes(&mut s, &mut out, &huffman(&lengths), &huffman(&[5u8; 30]), size)?;
            }
            2 => {
                let nlen = s.bits(5)? as usize + 257;
                let ndist = s.bits(5)? as usize + 1;
                let ncode = s.bits(4)? as usize + 4;
                let mut lengths = [0u8; 320];
                for &o in ORDER.iter().take(ncode) {
                    lengths[o] = s.bits(3)? as u8;
                }
                let lencode = huffman(&lengths[..19]);
                let mut index = 0;
                let mut lengths = [0u8; 320];
                while index < nlen + ndist {
                    let sym = s.decode(&lencode)?;
                    if sym < 16 {
                        lengths[index] = sym as u8;
                        index += 1;
                    } else {
                        let (value, repeat) = match sym {
                            16 => {
                                if index == 0 {
                                    return Err(tr("zip: repeat with no previous length", "zip: repetición sin largo previo").into());
                                }
                                (lengths[index - 1], 3 + s.bits(2)? as usize)
                            }
                            17 => (0, 3 + s.bits(3)? as usize),
                            _ => (0, 11 + s.bits(7)? as usize),
                        };
                        if index + repeat > nlen + ndist {
                            return Err(tr("zip: too many lengths", "zip: demasiados largos").into());
                        }
                        lengths[index..index + repeat].fill(value);
                        index += repeat;
                    }
                }
                let lencode = huffman(&lengths[..nlen]);
                let distcode = huffman(&lengths[nlen..nlen + ndist]);
                codes(&mut s, &mut out, &lencode, &distcode, size)?;
            }
            _ => return Err(tr("zip: invalid block type", "zip: tipo de bloque inválido").into()),
        }
        if out.len() > size {
            return Err(longer());
        }
        if last == 1 {
            return Ok(out);
        }
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
        *slot = c;
    }
    !data.iter().fold(!0u32, |c, &b| table[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8))
}

fn u16_at(d: &[u8], i: usize) -> usize {
    d.get(i..i + 2).map(|b| usize::from(u16::from_le_bytes([b[0], b[1]]))).unwrap_or(0)
}

fn u32_at(d: &[u8], i: usize) -> usize {
    d.get(i..i + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize).unwrap_or(0)
}

/// A file in a zip, as its index says.
struct Entry {
    name: String,
    method: usize,
    crc: u32,
    csize: usize,
    size: usize,
    local: usize,
}

fn index(zip: &[u8]) -> Result<Vec<Entry>, String> {
    let eocd = (0..zip.len().saturating_sub(21)).rev().take(70_000)
        .find(|&i| zip[i..i + 4] == [0x50, 0x4b, 0x05, 0x06]).ok_or_else(|| tr("zip: couldn't find the index", "zip: no encontré el índice"))?;
    let mut p = u32_at(zip, eocd + 16);
    let mut out = Vec::new();
    for _ in 0..u16_at(zip, eocd + 10) {
        if zip.get(p..p + 4) != Some(&[0x50, 0x4b, 0x01, 0x02]) {
            return Err(tr("zip: damaged index", "zip: índice dañado").into());
        }
        let (nlen, elen, clen) = (u16_at(zip, p + 28), u16_at(zip, p + 30), u16_at(zip, p + 32));
        out.push(Entry {
            name: String::from_utf8_lossy(zip.get(p + 46..p + 46 + nlen).ok_or_else(|| tr("zip: damaged name", "zip: nombre dañado"))?).into_owned(),
            method: u16_at(zip, p + 10), crc: u32_at(zip, p + 16) as u32, csize: u32_at(zip, p + 20), size: u32_at(zip, p + 24), local: u32_at(zip, p + 42),
        });
        p += 46 + nlen + elen + clen;
    }
    Ok(out)
}

fn content(zip: &[u8], e: &Entry) -> Result<Vec<u8>, String> {
    let data_at = e.local + 30 + u16_at(zip, e.local + 26) + u16_at(zip, e.local + 28);
    let raw = zip.get(data_at..data_at + e.csize).ok_or_else(|| tr("zip: incomplete file", "zip: archivo incompleto"))?;
    let bytes = match e.method {
        0 => raw.to_vec(),
        8 => inflate(raw, e.size)?,
        m => return Err(trf!("zip: compression method {m} isn't supported", "zip: método de compresión {m} no soportado")),
    };
    if bytes.len() != e.size || crc32(&bytes) != e.crc {
        return Err(trf!("zip: {} arrived damaged (CRC)", "zip: {} llegó dañado (CRC)", e.name));
    }
    Ok(bytes)
}

/// One file of the zip, by its name (in any case), if it has it and it weighs `most` at most.
pub fn member(zip: &[u8], name: &str, most: usize) -> Result<Option<Vec<u8>>, String> {
    match index(zip)?.iter().find(|e| e.name.eq_ignore_ascii_case(name)) {
        Some(e) if e.size > most => Err(trf!("zip: {name} is too large", "zip: {name} es demasiado grande")),
        Some(e) => content(zip, e).map(Some),
        None => Ok(None),
    }
}

/// Extract every file of the zip into `target` (never outside it). Returns the names.
pub fn extract(zip: &[u8], target: &Path) -> Result<Vec<String>, String> {
    let mut names = Vec::new();
    for e in index(zip)? {
        let rel = Path::new(&e.name);
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            continue; // absolute paths or "..": never outside the target
        }
        let out_path = target.join(rel);
        if e.name.ends_with('/') {
            std::fs::create_dir_all(&out_path).map_err(|e| e.to_string())?;
            continue;
        }
        let bytes = content(zip, &e)?;
        if let Some(d) = out_path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        std::fs::write(&out_path, bytes).map_err(|e| format!("{}: {e}", out_path.display()))?;
        names.push(e.name);
    }
    Ok(names)
}

/// A zip of these files, stored, for the tests that read one.
#[cfg(test)]
pub(crate) fn stored(files: &[(&str, &str)]) -> Vec<u8> {
    let (mut out, mut index) = (Vec::new(), Vec::new());
    for (name, text) in files {
        let (crc, len) = (crc32(text.as_bytes()).to_le_bytes(), (text.len() as u32).to_le_bytes());
        let at = (out.len() as u32).to_le_bytes();
        let common = [&[20, 0, 0, 0, 0, 0, 0, 0, 0, 0][..], &crc, &len, &len, &(name.len() as u16).to_le_bytes(), &[0, 0]].concat();
        out.extend([&b"PK\x03\x04"[..], &common, name.as_bytes(), text.as_bytes()].concat());
        index.extend([&b"PK\x01\x02\x14\0"[..], &common, &[0; 10], &at, name.as_bytes()].concat());
    }
    let (at, n) = ((out.len() as u32).to_le_bytes(), (files.len() as u16).to_le_bytes());
    let len = (index.len() as u32).to_le_bytes();
    out.extend(index);
    out.extend([&b"PK\x05\x06\0\0\0\0"[..], &n, &n, &len, &at, &[0, 0]].concat());
    out
}

/// Decompress a .gz file (one member, as release downloads are).
pub fn gunzip(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() < 18 || data[0] != 0x1f || data[1] != 0x8b || data[2] != 8 {
        return Err(tr("not a gzip file", "no es un archivo gzip").into());
    }
    let flags = data[3];
    let mut p = 10;
    if flags & 4 != 0 {
        p += 2 + u16_at(data, p); // FEXTRA
    }
    for bit in [8u8, 16] {
        if flags & bit != 0 {
            // FNAME, FCOMMENT: zero-terminated
            p += data.get(p..).and_then(|d| d.iter().position(|&b| b == 0)).ok_or_else(|| tr("damaged gzip", "gzip dañado"))? + 1;
        }
    }
    if flags & 2 != 0 {
        p += 2; // FHCRC
    }
    let size = u32_at(data, data.len() - 4);
    let out = inflate(data.get(p..data.len() - 8).ok_or_else(|| tr("damaged gzip", "gzip dañado"))?, size)?;
    if crc32(&out) != u32_at(data, data.len() - 8) as u32 {
        return Err(tr("gzip: arrived damaged (CRC)", "gzip: llegó dañado (CRC)").into());
    }
    Ok(out)
}

/// The contents of the first regular file named `name` (whatever its folder) in a tar archive.
pub fn tar_member(tar: &[u8], name: &str) -> Option<Vec<u8>> {
    let mut p = 0;
    while p + 512 <= tar.len() {
        let h = &tar[p..p + 512];
        if h.iter().all(|&b| b == 0) {
            return None;
        }
        let field = |a: usize, b: usize| String::from_utf8_lossy(&h[a..b]).trim_end_matches('\0').to_string();
        let mut path = field(0, 100);
        let prefix = field(345, 500);
        if !prefix.is_empty() && &h[257..262] == b"ustar" {
            path = format!("{prefix}/{path}");
        }
        let size = usize::from_str_radix(field(124, 136).trim(), 8).unwrap_or(0);
        let kind = h[156];
        let start = p + 512;
        if (kind == b'0' || kind == 0) && Path::new(&path).file_name().is_some_and(|n| n == name) {
            return tar.get(start..start + size).map(<[u8]>::to_vec);
        }
        p = start + size.div_ceil(512) * 512;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn unhex(h: &str) -> Vec<u8> {
        (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect()
    }

    /// Made with Python's zipfile: "bin/" (a folder), "bin/ark" (stored),
    /// "share/doc/README" (deflated), and three that try to get out of the
    /// target: "../evil", "/abs" and "bin/../../evil2".
    const ZIP: &str = concat!(
    "504b0304140000000000000021000000000000000000000000000400000062696e2f504b0304140000000000000021000db8",
    "728813000000130000000700000062696e2f61726b23212f62696e2f73680a6563686f2061726b0a504b0304140000000800",
    "000021005af9e04b09000000a00000001000000073686172652f646f632f524541444d45732cca56701cc41800504b030414",
    "0000000000000021005b0cf8920700000007000000070000002e2e2f6576696c65736361706564504b030414000000000000",
    "0021005676dfa60800000008000000040000002f6162736162736f6c757465504b0304140000000000000021001553943a0b",
    "0000000b0000000f00000062696e2f2e2e2f2e2e2f6576696c326573636170656420746f6f504b0102140314000000000000",
    "00210000000000000000000000000004000000000000000000000080010000000062696e2f504b0102140314000000000000",
    "0021000db87288130000001300000007000000000000000000000080012200000062696e2f61726b504b0102140314000000",
    "0800000021005af9e04b09000000a000000010000000000000000000000080015a00000073686172652f646f632f52454144",
    "4d45504b01021403140000000000000021005b0cf89207000000070000000700000000000000000000008001910000002e2e",
    "2f6576696c504b01021403140000000000000021005676dfa608000000080000000400000000000000000000008001bd0000",
    "002f616273504b01021403140000000000000021001553943a0b0000000b0000000f00000000000000000000008001e70000",
    "0062696e2f2e2e2f2e2e2f6576696c32504b05060000000006000600490100001f0100000000",
    );

    /// Raw deflate from zlib: a stored block, a fixed-Huffman block, and a
    /// dynamic-Huffman one (of `lcg_text(400)`).
    const STORED: &str = "010c00f3ff73746f72656420626c6f636b";
    const FIXED: &str = "cb48cdc9c957c8402701";
    const DYNAMIC: &str = concat!(
    "2d90c11544210803ef56616b04837efb2f6013dc130f0843600e20588b83e48952041931072e4f760caaceefc6a99a8e8cc5",
    "04b672d55f4cdc2d3df3a378e2409c2c0c708b87fcdcb78eaecfaed772f41ef595a77ca87e6ac13e4e73badffc28e9f07c52",
    "fc130b496cfb333fd2fe106ffef13517a13bb2f5f1ee94af94ce3cf96ceee0955e7c5ef3f17c6a9edebbc4d55bf4272ddefd",
    "97f6b7cce17faf740595fb4fc3b93814ef717457287eef2fe684ffd7feff77e4fa01",
    );

    /// gzip with a file name (FNAME) of "gzip payload " ten times.
    const GZIP: &str = concat!(
    "1f8b08080000000002ff636f7272616c2e746172004bafca2c502848acccc94f4c51481f080e00eb9eda0382000000",
    );

    /// The text DYNAMIC holds: letters picked by a small LCG, so they repeat unevenly.
    fn lcg_text(n: usize) -> Vec<u8> {
        let alphabet = b"aaaabbbccdeeeeeeffghij \n";
        let mut x: u64 = 12345;
        (0..n).map(|_| {
            x = (x * 1103515245 + 12345) & 0x7fff_ffff;
            alphabet[(x % 24) as usize]
        }).collect()
    }

    /// An empty folder of its own, with `out/` inside as the target.
    fn scratch(name: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("corral-zip-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let out = base.join("out");
        (base, out)
    }

    #[test]
    fn extracts_stored_deflated_and_folders() {
        let (base, out) = scratch("ok");
        let names = extract(&unhex(ZIP), &out).unwrap();
        assert_eq!(names, ["bin/ark", "share/doc/README"]);
        assert_eq!(std::fs::read(out.join("bin/ark")).unwrap(), b"#!/bin/sh\necho ark\n");
        assert_eq!(std::fs::read(out.join("share/doc/README")).unwrap(), b"Ark ".repeat(40));
        assert!(out.join("bin").is_dir());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn never_writes_outside_the_target() {
        let (base, out) = scratch("escape");
        extract(&unhex(ZIP), &out).unwrap();
        assert!(!base.join("evil").exists());
        assert!(!base.join("evil2").exists());
        assert!(!out.join("abs").exists());
        let mut everything = Vec::new();
        let mut stack = vec![base.clone()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                everything.push(p.strip_prefix(&base).unwrap().to_string_lossy().into_owned());
                if p.is_dir() {
                    stack.push(p);
                }
            }
        }
        everything.sort();
        assert_eq!(everything, ["out", "out/bin", "out/bin/ark", "out/share", "out/share/doc", "out/share/doc/README"]);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_damaged_file_is_refused() {
        let (base, out) = scratch("crc");
        let mut zip = unhex(ZIP);
        let at = zip.windows(8).position(|w| w == b"echo ark").unwrap();
        zip[at] = b'E';
        let e = extract(&zip, &out).unwrap_err();
        assert!(e.contains("CRC"), "{e}");
        assert!(!out.join("bin/ark").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn unknown_methods_and_broken_archives_are_errors() {
        let (base, out) = scratch("bad");
        // The central directory says method 12 (bzip2) for README.
        let mut zip = unhex(ZIP);
        let name = b"share/doc/README";
        let entry = zip.windows(4).enumerate()
            .filter(|(_, w)| *w == [0x50, 0x4b, 0x01, 0x02])
            .map(|(i, _)| i)
            .find(|&i| zip[i + 46..].starts_with(name)).unwrap();
        zip[entry + 10] = 12;
        assert!(extract(&zip, &out).unwrap_err().contains("12"));
        let good = unhex(ZIP);
        assert!(extract(&good[..good.len() - 30], &out).is_err(), "cut before the index");
        assert!(extract(&good[..100], &out).is_err(), "no index at all");
        assert!(extract(b"not a zip", &out).is_err());
        assert!(extract(b"", &out).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn inflates_the_three_block_kinds() {
        assert_eq!(inflate(&unhex(STORED), 100).unwrap(), b"stored block");
        assert_eq!(inflate(&unhex(FIXED), 100).unwrap(), b"hello hello hello hello");
        assert_eq!(inflate(&unhex(DYNAMIC), 400).unwrap(), lcg_text(400));
        assert!(inflate(&unhex(DYNAMIC), 100).is_err_and(|e| e == longer()), "it held more than it said");
        assert!(inflate(&unhex(STORED), 5).is_err_and(|e| e == longer()));
    }

    #[test]
    fn broken_deflate_is_an_error_not_a_panic() {
        let dynamic = unhex(DYNAMIC);
        for cut in [1, 2, 10, dynamic.len() / 2, dynamic.len() - 1] {
            assert!(inflate(&dynamic[..cut], 400).is_err(), "cut at {cut}");
        }
        assert!(inflate(&[], 0).is_err());
        assert!(inflate(&[0x07], 0).is_err(), "block type 3 doesn't exist");
        assert!(inflate(&[0x01, 0x05, 0x00, 0x00, 0x00], 0).is_err(), "stored LEN without its complement");
        // Random bytes: whatever they decode to, inflate has to return.
        let mut garbage = 0x9e3779b9u32;
        for _ in 0..200 {
            let data: Vec<u8> = (0..64).map(|_| {
                garbage ^= garbage << 13;
                garbage ^= garbage >> 17;
                garbage ^= garbage << 5;
                garbage as u8
            }).collect();
            let _ = inflate(&data, 1 << 20); // must return, whatever it says
        }
    }

    #[test]
    fn gunzip_reads_one_member() {
        let gz = unhex(GZIP);
        assert_eq!(gz[3] & 8, 8, "the fixture carries a file name");
        assert_eq!(gunzip(&gz).unwrap(), b"gzip payload ".repeat(10));
        let mut damaged = gz.clone();
        let n = damaged.len();
        damaged[n - 8] ^= 1; // the CRC
        assert!(gunzip(&damaged).is_err());
        assert!(gunzip(&gz[..17]).is_err(), "too short");
        assert!(gunzip(b"PK\x03\x04 not gzip at all").is_err());
    }

    /// A tar header block (ustar) for a file or a folder.
    fn tar_header(name: &str, prefix: &str, size: usize, kind: u8) -> Vec<u8> {
        let mut h = vec![0u8; 512];
        h[..name.len()].copy_from_slice(name.as_bytes());
        let size = format!("{size:011o}");
        h[124..135].copy_from_slice(size.as_bytes());
        h[156] = kind;
        h[257..262].copy_from_slice(b"ustar");
        h[345..345 + prefix.len()].copy_from_slice(prefix.as_bytes());
        h
    }

    fn tar_file(name: &str, prefix: &str, body: &[u8]) -> Vec<u8> {
        let mut t = tar_header(name, prefix, body.len(), b'0');
        t.extend_from_slice(body);
        t.resize(t.len().div_ceil(512) * 512, 0);
        t
    }

    #[test]
    fn tar_member_finds_a_file_by_name() {
        let mut tar = tar_file("README", "corral-term", b"hello");
        tar.extend(tar_header("fresh", "pkg", 0, b'5')); // a folder named like a file we want
        tar.extend(tar_file("fresh", "fresh-editor-0.5.9/bin", &[7u8; 600]));
        tar.extend(vec![0u8; 1024]);
        assert_eq!(tar_member(&tar, "README").unwrap(), b"hello");
        assert_eq!(tar_member(&tar, "fresh").unwrap(), vec![7u8; 600]);
        assert!(tar_member(&tar, "missing").is_none());
        // A header that claims more than there is.
        let mut short = tar_header("big", "", 10_000, b'0');
        short.extend_from_slice(&[1u8; 100]);
        assert!(tar_member(&short, "big").is_none());
        assert!(tar_member(&[], "README").is_none());
    }
}
