//! Export & Import data tabular: CSV (RFC 4180) dan Excel (.xlsx OOXML) murni Rust.
//! Tidak bergantung pada crate eksternal tambahan selain `flate2` (Deflate) yang sudah ada.

use crate::db::{self, fq, lit, q, row_strings};
use crate::designer::{build_data_clauses, TableDataReq};
use crate::{store, transfer};
use flate2::read::DeflateDecoder;
use flate2::write::DeflateEncoder;
use flate2::Compression;
use mysql::prelude::*;
use mysql::{Params, Value};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

// --------------------------------------------------------------------------
// ZIP minimalis (Stored & Deflate) berbasis flate2 + IEEE CRC-32
// --------------------------------------------------------------------------

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}
fn read_u16(b: &[u8], i: usize) -> Result<u16, String> {
    b.get(i..i + 2).and_then(|s| s.try_into().ok()).map(u16::from_le_bytes).ok_or_else(|| "File ZIP/XLSX rusak (header pendek).".into())
}
fn read_u32(b: &[u8], i: usize) -> Result<u32, String> {
    b.get(i..i + 4).and_then(|s| s.try_into().ok()).map(u32::from_le_bytes).ok_or_else(|| "File ZIP/XLSX rusak (header pendek).".into())
}

pub fn zip_write(entries: &[(&str, Vec<u8>)]) -> Result<Vec<u8>, String> {
    struct CdRec {
        name: Vec<u8>,
        crc: u32,
        comp_len: u32,
        uncomp_len: u32,
        method: u16,
        offset: u32,
    }
    let mut out = Vec::new();
    let mut cds = Vec::with_capacity(entries.len());

    for (name_str, raw) in entries {
        let name = name_str.as_bytes().to_vec();
        let crc = crc32(raw);
        let uncomp_len = u32::try_from(raw.len()).map_err(|_| "Data .xlsx melebihi batas ukuran ZIP 4 GB.")?;
        let mut enc = DeflateEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(raw).map_err(|e| e.to_string())?;
        let deflated = enc.finish().map_err(|e| e.to_string())?;
        let (method, payload): (u16, &[u8]) = if deflated.len() < raw.len() { (8, &deflated) } else { (0, raw) };
        let comp_len = u32::try_from(payload.len()).map_err(|_| "Data .xlsx melebihi batas ukuran ZIP 4 GB.")?;
        let offset = u32::try_from(out.len()).map_err(|_| "Data .xlsx melebihi batas ukuran ZIP 4 GB.")?;

        push_u32(&mut out, 0x0403_4B50);
        push_u16(&mut out, 20);
        push_u16(&mut out, 0x0800); // UTF-8 filename flag
        push_u16(&mut out, method);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0x5421);
        push_u32(&mut out, crc);
        push_u32(&mut out, comp_len);
        push_u32(&mut out, uncomp_len);
        push_u16(&mut out, u16::try_from(name.len()).map_err(|_| "Nama file ZIP terlalu panjang.")?);
        push_u16(&mut out, 0);
        out.extend_from_slice(&name);
        out.extend_from_slice(payload);

        cds.push(CdRec { name, crc, comp_len, uncomp_len, method, offset });
    }

    let cd_offset = u32::try_from(out.len()).map_err(|_| "File .xlsx terlalu besar.")?;
    for c in &cds {
        push_u32(&mut out, 0x0201_4B50);
        push_u16(&mut out, 20);
        push_u16(&mut out, 20);
        push_u16(&mut out, 0x0800);
        push_u16(&mut out, c.method);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0x5421);
        push_u32(&mut out, c.crc);
        push_u32(&mut out, c.comp_len);
        push_u32(&mut out, c.uncomp_len);
        push_u16(&mut out, c.name.len() as u16);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0);
        push_u16(&mut out, 0);
        push_u32(&mut out, 0);
        push_u32(&mut out, c.offset);
        out.extend_from_slice(&c.name);
    }
    let cd_size = u32::try_from(out.len() as u64 - u64::from(cd_offset)).map_err(|_| "Direktori .xlsx terlalu besar.")?;
    let count = u16::try_from(cds.len()).map_err(|_| "Terlalu banyak entri .xlsx.")?;

    push_u32(&mut out, 0x0605_4B50);
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, count);
    push_u16(&mut out, count);
    push_u32(&mut out, cd_size);
    push_u32(&mut out, cd_offset);
    push_u16(&mut out, 0);
    Ok(out)
}

pub fn zip_read(bytes: &[u8]) -> Result<HashMap<String, Vec<u8>>, String> {
    if bytes.len() < 22 {
        return Err("File bukan arsip .xlsx / ZIP yang valid.".into());
    }
    let min_pos = bytes.len().saturating_sub(22 + 65535);
    let mut eocd = None;
    for pos in (min_pos..=bytes.len() - 22).rev() {
        if bytes[pos..pos + 4] == [0x50, 0x4B, 0x05, 0x06] {
            eocd = Some(pos);
            break;
        }
    }
    let eocd = eocd.ok_or("Format .xlsx tidak valid (EOCD tidak ditemukan).")?;
    let count = read_u16(bytes, eocd + 10)? as usize;
    let cd_size = read_u32(bytes, eocd + 12)? as usize;
    let cd_off = read_u32(bytes, eocd + 16)? as usize;
    if cd_off.saturating_add(cd_size) > bytes.len() {
        return Err("Struktur direktori .xlsx rusak.".into());
    }

    let mut out = HashMap::with_capacity(count);
    let mut p = cd_off;
    for _ in 0..count {
        if read_u32(bytes, p)? != 0x0201_4B50 {
            return Err("Entri direktori .xlsx tidak valid.".into());
        }
        let method = read_u16(bytes, p + 10)?;
        let comp_size = read_u32(bytes, p + 20)? as usize;
        let name_len = read_u16(bytes, p + 28)? as usize;
        let extra_len = read_u16(bytes, p + 30)? as usize;
        let cmt_len = read_u16(bytes, p + 32)? as usize;
        let local_off = read_u32(bytes, p + 42)? as usize;
        let name = String::from_utf8_lossy(bytes.get(p + 46..p + 46 + name_len).ok_or("Nama entri .xlsx terpotong.")?).into_owned();
        p += 46 + name_len + extra_len + cmt_len;

        if read_u32(bytes, local_off)? != 0x0403_4B50 {
            return Err(format!("Header lokal '{name}' di .xlsx tidak valid."));
        }
        let l_name = read_u16(bytes, local_off + 26)? as usize;
        let l_extra = read_u16(bytes, local_off + 28)? as usize;
        let data_start = local_off + 30 + l_name + l_extra;
        let compressed = bytes.get(data_start..data_start + comp_size).ok_or_else(|| format!("Data '{name}' di .xlsx terpotong."))?;
        let data = match method {
            0 => compressed.to_vec(),
            8 => {
                let mut dec = DeflateDecoder::new(compressed);
                let mut buf = Vec::new();
                dec.read_to_end(&mut buf).map_err(|e| format!("Gagal mendekompresi '{name}': {e}"))?;
                buf
            }
            m => return Err(format!("Metode kompresi ZIP ({m}) pada '{name}' tidak didukung.")),
        };
        out.insert(name, data);
    }
    Ok(out)
}

// --------------------------------------------------------------------------
// CSV Engine (RFC 4180)
// --------------------------------------------------------------------------

pub fn detect_csv_delimiter(sample: &str) -> char {
    let s = sample.strip_prefix('\u{FEFF}').unwrap_or(sample);
    let mut in_q = false;
    let (mut comma, mut semi, mut tab) = (0usize, 0usize, 0usize);
    for c in s.chars().take(4096) {
        if c == '"' {
            in_q = !in_q;
        } else if !in_q {
            if c == '\n' || c == '\r' {
                break;
            }
            match c {
                ',' => comma += 1,
                ';' => semi += 1,
                '\t' => tab += 1,
                _ => {}
            }
        }
    }
    if semi > comma && semi >= tab {
        ';'
    } else if tab > comma && tab > semi {
        '\t'
    } else {
        ','
    }
}

pub fn parse_csv(text: &str, delim: char) -> Vec<Vec<String>> {
    let s = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cell = String::new();
    let mut in_q = false;
    let mut chars = s.chars().peekable();

    while let Some(c) = chars.next() {
        if in_q {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cell.push('"');
                } else {
                    in_q = false;
                }
            } else {
                cell.push(c);
            }
        } else if c == '"' && cell.is_empty() {
            in_q = true;
        } else if c == delim {
            row.push(std::mem::take(&mut cell));
        } else if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            row.push(std::mem::take(&mut cell));
            rows.push(std::mem::take(&mut row));
        } else if c == '\n' {
            row.push(std::mem::take(&mut cell));
            rows.push(std::mem::take(&mut row));
        } else {
            cell.push(c);
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    // Buang baris kosong paling akhir bila ada newline penutup
    if rows.last().is_some_and(|r| r.len() == 1 && r[0].is_empty()) {
        rows.pop();
    }
    rows
}

fn write_csv_cell<W: Write>(w: &mut W, s: &str, delim: char) -> std::io::Result<()> {
    let needs_q = s.contains(delim) || s.contains('"') || s.contains('\n') || s.contains('\r');
    if !needs_q {
        w.write_all(s.as_bytes())
    } else {
        w.write_all(b"\"")?;
        for b in s.as_bytes() {
            if *b == b'"' {
                w.write_all(b"\"\"")?;
            } else {
                w.write_all(&[*b])?;
            }
        }
        w.write_all(b"\"")
    }
}

pub fn write_csv_file(path: &str, columns: &[String], rows: &[Vec<Option<String>>], delim: char, bom: bool) -> Result<(), String> {
    let f = File::create(path).map_err(|e| format!("Gagal membuat file CSV: {e}"))?;
    let mut w = BufWriter::with_capacity(64 * 1024, f);
    if bom {
        w.write_all(&[0xEF, 0xBB, 0xBF]).map_err(|e| e.to_string())?;
    }
    for (i, c) in columns.iter().enumerate() {
        if i > 0 {
            w.write_all(delim.encode_utf8(&mut [0; 4]).as_bytes()).map_err(|e| e.to_string())?;
        }
        write_csv_cell(&mut w, c, delim).map_err(|e| e.to_string())?;
    }
    w.write_all(b"\r\n").map_err(|e| e.to_string())?;
    for row in rows {
        for (i, v) in row.iter().enumerate() {
            if i > 0 {
                w.write_all(delim.encode_utf8(&mut [0; 4]).as_bytes()).map_err(|e| e.to_string())?;
            }
            if let Some(s) = v {
                write_csv_cell(&mut w, s, delim).map_err(|e| e.to_string())?;
            }
        }
        w.write_all(b"\r\n").map_err(|e| e.to_string())?;
    }
    w.flush().map_err(|e| e.to_string())
}

// --------------------------------------------------------------------------
// OOXML Excel (.xlsx) Writer & Reader
// --------------------------------------------------------------------------

pub fn col_letters(mut idx: usize) -> String {
    let mut s = String::new();
    loop {
        s.push((b'A' + (idx % 26) as u8) as char);
        if idx < 26 {
            break;
        }
        idx = idx / 26 - 1;
    }
    s.chars().rev().collect()
}

pub fn col_index(cell_ref: &str) -> Option<usize> {
    let mut idx = 0usize;
    let mut seen = false;
    for b in cell_ref.bytes() {
        if b.is_ascii_alphabetic() {
            seen = true;
            idx = idx * 26 + usize::from(b.to_ascii_uppercase() - b'A') + 1;
        } else {
            break;
        }
    }
    if seen {
        Some(idx - 1)
    } else {
        None
    }
}

pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' | '\r' => out.push(c),
            c if (c as u32) < 0x20 => {}
            c => out.push(c),
        }
    }
    out
}

pub fn xml_unescape(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while let Some(amp) = s[i..].find('&') {
        out.push_str(&s[i..i + amp]);
        let rest = &s[i + amp + 1..];
        if let Some(semi) = rest.find(';') {
            let ent = &rest[..semi];
            let rep = match ent {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ if ent.starts_with("#x") || ent.starts_with("#X") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32),
                _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(ch) = rep {
                out.push(ch);
                i += amp + 1 + semi + 1;
                continue;
            }
        }
        out.push('&');
        i += amp + 1;
    }
    out.push_str(&s[i..]);
    out
}

fn is_excel_number(s: &str) -> bool {
    if s.is_empty() || s.len() > 15 {
        return false;
    }
    let body = s.strip_prefix('-').unwrap_or(s);
    if body.is_empty() {
        return false;
    }
    // Pertahankan string bernol di depan (mis. NIP '00123') sebagai teks.
    if body.starts_with('0') && body.len() > 1 && !body.starts_with("0.") {
        return false;
    }
    let mut dot = false;
    for b in body.bytes() {
        if b == b'.' {
            if dot {
                return false;
            }
            dot = true;
        } else if !b.is_ascii_digit() {
            return false;
        }
    }
    !body.ends_with('.')
}

pub fn write_xlsx_file(path: &str, sheet_name: &str, columns: &[String], rows: &[Vec<Option<String>>]) -> Result<(), String> {
    let sname: String = sheet_name.chars().filter(|c| !matches!(c, '[' | ']' | ':' | '*' | '?' | '/' | '\\')).take(31).collect();
    let sname = if sname.trim().is_empty() { "Data".to_string() } else { sname.trim().to_string() };

    let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
  <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>
</Types>"#;

    let root_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;

    let workbook = format!(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets><sheet name="{}" sheetId="1" r:id="rId1"/></sheets>
</workbook>"#,
        xml_escape(&sname)
    );

    let wb_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles" Target="styles.xml"/>
</Relationships>"#;

    let styles = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <fonts count="2"><font><sz val="11"/><name val="Calibri"/></font><font><b/><sz val="11"/><name val="Calibri"/></font></fonts>
  <fills count="2"><fill><patternFill patternType="none"/></fill><fill><patternFill patternType="gray125"/></fill></fills>
  <borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>
  <cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
  <cellXfs count="2"><xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/><xf numFmtId="0" fontId="1" fillId="0" borderId="0" xfId="0" applyFont="1"/></cellXfs>
</styleSheet>"#;

    let mut sheet = String::from(
        r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
<sheetViews><sheetView workbookViewId="0"><pane ySplit="1" topLeftCell="A2" activePane="bottomLeft" state="frozen"/></sheetView></sheetViews>
<sheetData>"#,
    );
    let letters: Vec<String> = (0..columns.len()).map(col_letters).collect();
    sheet.push_str(r#"<row r="1">"#);
    for (ci, col) in columns.iter().enumerate() {
        sheet.push_str(&format!(r#"<c r="{}1" s="1" t="inlineStr"><is><t>{}</t></is></c>"#, letters[ci], xml_escape(col)));
    }
    sheet.push_str("</row>");

    for (ri, row) in rows.iter().enumerate() {
        let rnum = ri + 2;
        sheet.push_str(&format!(r#"<row r="{rnum}">"#));
        for (ci, val) in row.iter().enumerate() {
            let Some(v) = val else { continue };
            let cref = format!("{}{rnum}", letters[ci]);
            if is_excel_number(v) {
                sheet.push_str(&format!(r#"<c r="{cref}" t="n"><v>{v}</v></c>"#));
            } else {
                let esc_v = xml_escape(v);
                let preserve =
                    if v.starts_with(char::is_whitespace) || v.ends_with(char::is_whitespace) { r#" xml:space="preserve""# } else { "" };
                sheet.push_str(&format!(r#"<c r="{cref}" t="inlineStr"><is><t{preserve}>{esc_v}</t></is></c>"#));
            }
        }
        sheet.push_str("</row>");
    }
    sheet.push_str("</sheetData></worksheet>");

    let zip = zip_write(&[
        ("[Content_Types].xml", content_types.as_bytes().to_vec()),
        ("_rels/.rels", root_rels.as_bytes().to_vec()),
        ("xl/workbook.xml", workbook.into_bytes()),
        ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes().to_vec()),
        ("xl/styles.xml", styles.as_bytes().to_vec()),
        ("xl/worksheets/sheet1.xml", sheet.into_bytes()),
    ])?;
    fs::write(path, zip).map_err(|e| format!("Gagal menulis file Excel: {e}"))
}

fn attr_val(attrs: &str, name: &str) -> Option<String> {
    for qch in ['"', '\''] {
        let pat = format!("{name}={qch}");
        if let Some(pos) = attrs.find(&pat) {
            let start = pos + pat.len();
            if let Some(end) = attrs[start..].find(qch) {
                return Some(attrs[start..start + end].to_string());
            }
        }
    }
    None
}

fn extract_tag_text(xml: &str, tag: &str) -> String {
    let mut out = String::new();
    let mut pos = 0;
    let open1 = format!("<{tag}>");
    let open2 = format!("<{tag} ");
    let close = format!("</{tag}>");
    while pos < xml.len() {
        let m1 = xml[pos..].find(&open1);
        let m2 = xml[pos..].find(&open2);
        let start = match (m1, m2) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let Some(rel) = start else { break };
        let abs = pos + rel;
        let Some(gt) = xml[abs..].find('>') else { break };
        let body_start = abs + gt + 1;
        let Some(cl) = xml[body_start..].find(&close) else { break };
        out.push_str(&xml_unescape(&xml[body_start..body_start + cl]));
        pos = body_start + cl + close.len();
    }
    out
}

fn parse_shared_strings(xml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = xml[pos..].find("<si") {
        let abs = pos + rel;
        let Some(gt) = xml[abs..].find('>') else { break };
        let body_start = abs + gt + 1;
        if xml[abs..abs + gt].ends_with('/') {
            out.push(String::new());
            pos = body_start;
            continue;
        }
        let Some(cl) = xml[body_start..].find("</si>") else { break };
        out.push(extract_tag_text(&xml[body_start..body_start + cl], "t"));
        pos = body_start + cl + 5;
    }
    out
}

fn parse_sheet_xml(xml: &str, sst: &[String]) -> Vec<Vec<String>> {
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut pos = 0;
    while let Some(r_rel) = xml[pos..].find("<row") {
        let r_abs = pos + r_rel;
        let Some(r_gt) = xml[r_abs..].find('>') else { break };
        if xml[r_abs..r_abs + r_gt].ends_with('/') {
            pos = r_abs + r_gt + 1;
            continue;
        }
        let r_body = r_abs + r_gt + 1;
        let Some(r_cl) = xml[r_body..].find("</row>") else { break };
        let r_xml = &xml[r_body..r_body + r_cl];
        pos = r_body + r_cl + 6;

        let mut row: Vec<String> = Vec::new();
        let mut cpos = 0;
        while let Some(c_rel) = r_xml[cpos..].find("<c") {
            let c_abs = cpos + c_rel;
            let after_c = r_xml.as_bytes().get(c_abs + 2).copied().unwrap_or(0);
            if !matches!(after_c, b' ' | b'>' | b'/') {
                cpos = c_abs + 2;
                continue;
            }
            let Some(c_gt) = r_xml[c_abs..].find('>') else { break };
            let attrs = &r_xml[c_abs + 2..c_abs + c_gt];
            let self_close = attrs.ends_with('/');
            let c_body = c_abs + c_gt + 1;
            let (cell_xml, next_p) = if self_close {
                ("", c_body)
            } else if let Some(cl) = r_xml[c_body..].find("</c>") {
                (&r_xml[c_body..c_body + cl], c_body + cl + 4)
            } else {
                break;
            };
            cpos = next_p;

            let idx = attr_val(attrs, "r").and_then(|r| col_index(&r)).unwrap_or(row.len());
            let t = attr_val(attrs, "t").unwrap_or_default();
            let val = match t.as_str() {
                "s" => {
                    let sidx: usize = extract_tag_text(cell_xml, "v").trim().parse().unwrap_or(usize::MAX);
                    sst.get(sidx).cloned().unwrap_or_default()
                }
                "inlineStr" => extract_tag_text(cell_xml, "t"),
                "b" => {
                    if extract_tag_text(cell_xml, "v").trim() == "1" {
                        "1".into()
                    } else {
                        "0".into()
                    }
                }
                _ => extract_tag_text(cell_xml, "v"),
            };
            if idx >= row.len() {
                row.resize(idx + 1, String::new());
            }
            row[idx] = val;
        }
        rows.push(row);
    }
    let width = rows.iter().map(|r| r.len()).max().unwrap_or(0);
    for r in &mut rows {
        r.resize(width, String::new());
    }
    rows
}

pub struct XlsxWorkbook {
    pub sheets: Vec<String>,
    pub active_sheet: String,
    pub rows: Vec<Vec<String>>,
}

pub fn read_xlsx_workbook(path: &str, want_sheet: &str) -> Result<XlsxWorkbook, String> {
    let bytes = fs::read(path).map_err(|e| format!("Gagal membaca file Excel: {e}"))?;
    let files = zip_read(&bytes)?;
    let sst = files.get("xl/sharedStrings.xml").map(|b| parse_shared_strings(&String::from_utf8_lossy(b))).unwrap_or_default();

    let mut rel_targets: HashMap<String, String> = HashMap::new();
    if let Some(rels_b) = files.get("xl/_rels/workbook.xml.rels") {
        let rels_s = String::from_utf8_lossy(rels_b);
        let mut pos = 0;
        while let Some(rel) = rels_s[pos..].find("<Relationship") {
            let abs = pos + rel;
            let Some(gt) = rels_s[abs..].find('>') else { break };
            let attrs = &rels_s[abs..abs + gt];
            if let (Some(id), Some(tgt)) = (attr_val(attrs, "Id"), attr_val(attrs, "Target")) {
                let norm = tgt.trim_start_matches('/');
                let full = if norm.starts_with("xl/") { norm.to_string() } else { format!("xl/{norm}") };
                rel_targets.insert(id, full);
            }
            pos = abs + gt + 1;
        }
    }

    let mut sheet_list: Vec<(String, String)> = Vec::new();
    if let Some(wb_b) = files.get("xl/workbook.xml") {
        let wb_s = String::from_utf8_lossy(wb_b);
        let mut pos = 0;
        while let Some(rel) = wb_s[pos..].find("<sheet ") {
            let abs = pos + rel;
            let Some(gt) = wb_s[abs..].find('>') else { break };
            let attrs = &wb_s[abs..abs + gt];
            if let Some(name) = attr_val(attrs, "name").map(|s| xml_unescape(&s)) {
                let rid = attr_val(attrs, "r:id").or_else(|| attr_val(attrs, "id")).unwrap_or_default();
                let target = rel_targets.get(&rid).cloned().unwrap_or_else(|| format!("xl/worksheets/sheet{}.xml", sheet_list.len() + 1));
                sheet_list.push((name, target));
            }
            pos = abs + gt + 1;
        }
    }
    if sheet_list.is_empty() {
        sheet_list.push(("Sheet1".into(), "xl/worksheets/sheet1.xml".into()));
    }

    let chosen = sheet_list.iter().find(|(n, _)| !want_sheet.is_empty() && n == want_sheet).unwrap_or(&sheet_list[0]);
    let sheet_xml =
        files.get(&chosen.1).ok_or_else(|| format!("Worksheet '{}' ({}) tidak ditemukan di file .xlsx.", chosen.0, chosen.1))?;
    let rows = parse_sheet_xml(&String::from_utf8_lossy(sheet_xml), &sst);
    Ok(XlsxWorkbook { sheets: sheet_list.iter().map(|(n, _)| n.clone()).collect(), active_sheet: chosen.0.clone(), rows })
}

// --------------------------------------------------------------------------
// API Export & Import Tabular
// --------------------------------------------------------------------------

pub(crate) fn parse_delim_char(s: &str) -> char {
    parse_delim(s)
}

fn parse_delim(s: &str) -> char {
    match s {
        ";" | "semicolon" => ';',
        "\t" | "tab" | "\\t" => '\t',
        _ => ',',
    }
}

pub(crate) fn ensure_writable_path(path: &str, overwrite: bool) -> Result<(), String> {
    ensure_writable(path, overwrite)
}

fn ensure_writable(path: &str, overwrite: bool) -> Result<(), String> {
    if path.trim().is_empty() {
        return Err("Lokasi file tujuan wajib diisi.".into());
    }
    if !overwrite && Path::new(path).exists() {
        return Err(format!("File sudah ada: {path}."));
    }
    if let Some(parent) = Path::new(path).parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent).map_err(|e| format!("Gagal membuat folder tujuan: {e}"))?;
    }
    Ok(())
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ExportTableReq {
    pub conn_id: String,
    pub db_name: String,
    pub table: String,
    pub path: String,
    pub format: String,
    #[serde(default)]
    pub delimiter: String,
    #[serde(default = "yes")]
    pub bom: bool,
    #[serde(default)]
    pub where_clause: String,
    #[serde(default)]
    pub sort_col: String,
    #[serde(default)]
    pub sort_dir: String,
    #[serde(default)]
    pub filter_col: String,
    #[serde(default)]
    pub filter_op: String,
    #[serde(default)]
    pub filter_val: String,
    #[serde(default)]
    pub overwrite: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize)]
pub struct TabularExportResult {
    pub path: String,
    pub format: String,
    pub rows: usize,
    pub columns: usize,
    pub bytes: u64,
    pub duration_ms: u128,
}

pub fn export_table(req: &ExportTableReq, progress: &dyn Fn(transfer::Progress)) -> Result<TabularExportResult, String> {
    let sc = store::get(&req.conn_id)?;
    match sc.engine_kind() {
        crate::driver::Engine::Postgres => return crate::driver::pg::export_table(&sc, req, progress),
        crate::driver::Engine::Sqlite => return crate::driver::sqlite::export_table(&sc, req, progress),
        crate::driver::Engine::MariaDb | crate::driver::Engine::MySql => {}
    }
    let fmt = req.format.trim().to_lowercase();
    if !matches!(fmt.as_str(), "csv" | "xlsx") {
        return Err(format!("Format '{fmt}' tidak dikenal (gunakan csv atau xlsx)."));
    }
    if req.where_clause.contains(';') {
        return Err("Filter WHERE tidak boleh mengandung ';'.".into());
    }
    ensure_writable(req.path.trim(), req.overwrite)?;

    let t0 = Instant::now();
    let mut conn = db::connect(&sc, Some(&req.db_name))?;
    let col_infos = db::columns(&mut conn, &req.db_name, &req.table)?;
    let (filter_where, order_sql) = build_data_clauses(
        &col_infos,
        &TableDataReq {
            conn_id: req.conn_id.clone(),
            db_name: req.db_name.clone(),
            table: req.table.clone(),
            sort_col: req.sort_col.clone(),
            sort_dir: req.sort_dir.clone(),
            filter_col: req.filter_col.clone(),
            filter_op: req.filter_op.clone(),
            filter_val: req.filter_val.clone(),
            ..Default::default()
        },
    )?;

    let mut conds = Vec::new();
    if !filter_where.is_empty() {
        conds.push(format!("({})", filter_where.trim_start_matches(" WHERE ")));
    }
    if !req.where_clause.trim().is_empty() {
        conds.push(format!("({})", req.where_clause.trim()));
    }
    let where_sql = if conds.is_empty() { String::new() } else { format!(" WHERE {}", conds.join(" AND ")) };
    let cols: Vec<String> = col_infos.iter().map(|c| c.name.clone()).collect();
    let select = cols.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ");
    let table_fq = fq(&req.db_name, &req.table);

    let _ = conn.query_drop("SET SESSION TRANSACTION ISOLATION LEVEL REPEATABLE READ");
    let _ = conn.query_drop("START TRANSACTION WITH CONSISTENT SNAPSHOT");
    let total: u64 = conn.query_first(format!("SELECT COUNT(*) FROM {table_fq}{where_sql}")).map_err(db::err)?.unwrap_or(0);
    progress(transfer::Progress {
        job: "export_tabular".into(),
        stage: "data".into(),
        done: 0,
        total,
        message: format!("Membaca {} baris dari {}…", total, req.table),
    });

    let mut rows: Vec<Vec<Option<String>>> = Vec::with_capacity((total as usize).min(100_000));
    let mut cancelled = false;
    {
        let mut res = conn.exec_iter(format!("SELECT {select} FROM {table_fq}{where_sql}{order_sql}"), ()).map_err(db::err)?;
        for (i, r) in res.by_ref().enumerate() {
            if transfer::CANCEL.load(Ordering::SeqCst) {
                cancelled = true;
                break;
            }
            let row = r.map_err(db::err)?;
            rows.push(row_strings(&row));
            if (i + 1) % 2000 == 0 {
                progress(transfer::Progress {
                    job: "export_tabular".into(),
                    stage: "data".into(),
                    done: (i + 1) as u64,
                    total,
                    message: format!("Membaca {}/{} baris…", i + 1, total),
                });
            }
        }
    }
    let _ = conn.query_drop("ROLLBACK");
    if cancelled {
        return Err("Export dibatalkan oleh pengguna.".into());
    }

    let path = req.path.trim();
    progress(transfer::Progress {
        job: "export_tabular".into(),
        stage: "tulis".into(),
        done: total,
        total,
        message: format!("Menulis file {}…", fmt.to_uppercase()),
    });
    if fmt == "xlsx" {
        write_xlsx_file(path, &req.table, &cols, &rows)?;
    } else {
        write_csv_file(path, &cols, &rows, parse_delim(&req.delimiter), req.bom)?;
    }
    let bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    Ok(TabularExportResult {
        path: path.to_string(),
        format: fmt,
        rows: rows.len(),
        columns: cols.len(),
        bytes,
        duration_ms: t0.elapsed().as_millis(),
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct ExportRowsReq {
    pub path: String,
    pub format: String,
    #[serde(default)]
    pub sheet_name: String,
    #[serde(default)]
    pub delimiter: String,
    #[serde(default = "yes")]
    pub bom: bool,
    pub columns: Vec<String>,
    pub rows: Vec<Vec<Option<String>>>,
    #[serde(default)]
    pub overwrite: bool,
}

pub fn export_rows(req: &ExportRowsReq) -> Result<TabularExportResult, String> {
    let fmt = req.format.trim().to_lowercase();
    if !matches!(fmt.as_str(), "csv" | "xlsx") {
        return Err(format!("Format '{fmt}' tidak dikenal (gunakan csv atau xlsx)."));
    }
    if req.columns.is_empty() {
        return Err("Tidak ada kolom untuk diekspor.".into());
    }
    ensure_writable(req.path.trim(), req.overwrite)?;
    let t0 = Instant::now();
    let path = req.path.trim();
    if fmt == "xlsx" {
        let sheet = if req.sheet_name.trim().is_empty() { "Hasil Query" } else { req.sheet_name.trim() };
        write_xlsx_file(path, sheet, &req.columns, &req.rows)?;
    } else {
        write_csv_file(path, &req.columns, &req.rows, parse_delim(&req.delimiter), req.bom)?;
    }
    let bytes = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    Ok(TabularExportResult {
        path: path.to_string(),
        format: fmt,
        rows: req.rows.len(),
        columns: req.columns.len(),
        bytes,
        duration_ms: t0.elapsed().as_millis(),
    })
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct ImportPreviewReq {
    pub path: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub sheet: String,
    #[serde(default)]
    pub delimiter: String,
    #[serde(default = "yes")]
    pub has_header: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportPreview {
    pub format: String,
    pub sheets: Vec<String>,
    pub active_sheet: String,
    pub delimiter: String,
    pub columns: Vec<String>,
    pub sample_rows: Vec<Vec<String>>,
    pub total_rows: usize,
}

fn detect_format(path: &str, hint: &str) -> String {
    let h = hint.trim().to_lowercase();
    if h == "xlsx" || h == "csv" {
        return h;
    }
    if path.to_lowercase().ends_with(".xlsx") {
        "xlsx".into()
    } else {
        "csv".into()
    }
}

pub(crate) struct TabularSource {
    pub(crate) format: String,
    pub(crate) sheets: Vec<String>,
    pub(crate) active_sheet: String,
    pub(crate) delimiter: String,
    pub(crate) rows: Vec<Vec<String>>,
}

pub(crate) fn read_tabular_data(path: &str, format: &str, sheet: &str, delimiter: &str) -> Result<TabularSource, String> {
    let fmt = detect_format(path, format);
    if !Path::new(path).is_file() {
        return Err(format!("File tidak ditemukan: {path}"));
    }
    if fmt == "xlsx" {
        let wb = read_xlsx_workbook(path, sheet)?;
        Ok(TabularSource {
            format: "xlsx".into(),
            sheets: wb.sheets,
            active_sheet: wb.active_sheet,
            delimiter: String::new(),
            rows: wb.rows,
        })
    } else {
        let raw = fs::read_to_string(path).map_err(|e| format!("Gagal membaca file CSV (pastikan UTF-8): {e}"))?;
        let d = if delimiter.trim().is_empty() { detect_csv_delimiter(&raw) } else { parse_delim(delimiter) };
        let d_str = if d == '\t' { "\t".into() } else { d.to_string() };
        let rows = parse_csv(&raw, d);
        Ok(TabularSource { format: "csv".into(), sheets: Vec::new(), active_sheet: String::new(), delimiter: d_str, rows })
    }
}

pub fn import_preview(req: &ImportPreviewReq) -> Result<ImportPreview, String> {
    let src = read_tabular_data(req.path.trim(), &req.format, &req.sheet, &req.delimiter)?;
    let width = src.rows.iter().map(|r| r.len()).max().unwrap_or(0);
    if width == 0 {
        return Err("File tidak berisi kolom atau masih kosong.".into());
    }
    let (columns, data_rows): (Vec<String>, &[Vec<String>]) = if req.has_header && !src.rows.is_empty() {
        let mut h = src.rows[0].clone();
        h.resize(width, String::new());
        for (i, name) in h.iter_mut().enumerate() {
            if name.trim().is_empty() {
                *name = format!("Kolom {}", i + 1);
            }
        }
        (h, &src.rows[1..])
    } else {
        ((0..width).map(|i| format!("Kolom {}", i + 1)).collect(), &src.rows[..])
    };
    let sample_rows = data_rows.iter().take(10).cloned().collect();
    Ok(ImportPreview {
        format: src.format,
        sheets: src.sheets,
        active_sheet: src.active_sheet,
        delimiter: src.delimiter,
        columns,
        sample_rows,
        total_rows: data_rows.len(),
    })
}

#[derive(Debug, Clone, Deserialize)]
pub struct ImportColMap {
    pub file_col: usize,
    pub target_col: String,
    #[serde(default = "yes")]
    pub empty_as_null: bool,
    #[serde(default)]
    pub trim: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct ImportRunReq {
    pub conn_id: String,
    pub db_name: String,
    pub table: String,
    pub path: String,
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub sheet: String,
    #[serde(default)]
    pub delimiter: String,
    #[serde(default = "yes")]
    pub has_header: bool,
    #[serde(default)]
    pub write_mode: String,
    #[serde(default = "yes")]
    pub atomic: bool,
    #[serde(default)]
    pub batch_size: usize,
    pub mappings: Vec<ImportColMap>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TabularImportResult {
    pub ok: bool,
    pub rows_read: usize,
    pub rows_written: u64,
    pub rows_skipped: u64,
    pub duration_ms: u128,
    pub rolled_back: bool,
    pub error: Option<String>,
}

pub fn import_run(req: &ImportRunReq, progress: &dyn Fn(transfer::Progress)) -> Result<TabularImportResult, String> {
    let tc = store::get(&req.conn_id)?;
    match tc.engine_kind() {
        crate::driver::Engine::Postgres => return crate::driver::pg::import_run(&tc, req, progress),
        crate::driver::Engine::Sqlite => return crate::driver::sqlite::import_run(&tc, req, progress),
        crate::driver::Engine::MariaDb | crate::driver::Engine::MySql => {}
    }
    let write_mode = if req.write_mode.trim().is_empty() { "INSERT" } else { req.write_mode.trim() };
    if !matches!(write_mode, "INSERT" | "INSERT_IGNORE" | "UPSERT") {
        return Err(format!("Mode tulis '{write_mode}' tidak dikenal."));
    }
    if req.mappings.is_empty() {
        return Err("Petakan minimal satu kolom sebelum import.".into());
    }

    let t0 = Instant::now();
    let src = read_tabular_data(req.path.trim(), &req.format, &req.sheet, &req.delimiter)?;
    let data_rows: &[Vec<String>] = if req.has_header && !src.rows.is_empty() { &src.rows[1..] } else { &src.rows[..] };

    let mut tgt = db::connect(&tc, Some(&req.db_name))?;
    let tgt_cols = db::columns(&mut tgt, &req.db_name, &req.table)?;
    let valid: std::collections::HashSet<&str> = tgt_cols.iter().map(|c| c.name.as_str()).collect();
    for m in &req.mappings {
        if !valid.contains(m.target_col.as_str()) {
            return Err(format!("Kolom tujuan '{}' tidak ditemukan di {}.{}", m.target_col, req.db_name, req.table));
        }
    }

    db::enforce_strict(&mut tgt)?;
    if req.atomic {
        tgt.query_drop("START TRANSACTION").map_err(db::err)?;
    }

    let cols: Vec<String> = req.mappings.iter().map(|m| m.target_col.clone()).collect();
    let col_list = cols.iter().map(|c| q(c)).collect::<Vec<_>>().join(", ");
    let verb = if write_mode == "INSERT_IGNORE" { "INSERT IGNORE INTO" } else { "INSERT INTO" };
    let target_fq = fq(&req.db_name, &req.table);
    let build_sql = |n: usize| -> String {
        let one = format!("({})", vec!["?"; cols.len()].join(","));
        let values = vec![one; n].join(",");
        let mut s = format!("{verb} {target_fq} ({col_list}) VALUES {values}");
        if write_mode == "UPSERT" {
            let upd = cols.iter().map(|c| format!("{0}=VALUES({0})", q(c))).collect::<Vec<_>>().join(", ");
            s.push_str(" ON DUPLICATE KEY UPDATE ");
            s.push_str(&upd);
        }
        s
    };

    let per_batch = req.batch_size.clamp(1, 5000).min((60000 / cols.len()).max(1));
    let total = data_rows.len();
    let mut rows_written = 0u64;
    let mut rows_skipped = 0u64;

    for (bi, chunk) in data_rows.chunks(per_batch).enumerate() {
        if transfer::CANCEL.load(Ordering::SeqCst) {
            let mut rolled = false;
            if req.atomic {
                let _ = tgt.query_drop("ROLLBACK");
                rolled = true;
            }
            return Ok(TabularImportResult {
                ok: false,
                rows_read: bi * per_batch,
                rows_written,
                rows_skipped,
                duration_ms: t0.elapsed().as_millis(),
                rolled_back: rolled,
                error: Some("Import dibatalkan oleh pengguna.".into()),
            });
        }

        let mut params: Vec<Value> = Vec::with_capacity(chunk.len() * cols.len());
        for row in chunk {
            for m in &req.mappings {
                let raw = row.get(m.file_col).map(String::as_str).unwrap_or("");
                let s = if m.trim { raw.trim() } else { raw };
                if m.empty_as_null && s.is_empty() {
                    params.push(Value::NULL);
                } else {
                    params.push(Value::Bytes(s.as_bytes().to_vec()));
                }
            }
        }

        let sql = build_sql(chunk.len());
        if let Err(e) = tgt.exec_drop(sql, Params::Positional(params)) {
            let mut rolled = false;
            if req.atomic {
                let _ = tgt.query_drop("ROLLBACK");
                rolled = true;
            }
            let from_row = bi * per_batch + 1;
            let to_row = bi * per_batch + chunk.len();
            return Ok(TabularImportResult {
                ok: false,
                rows_read: to_row,
                rows_written: if rolled { 0 } else { rows_written },
                rows_skipped,
                duration_ms: t0.elapsed().as_millis(),
                rolled_back: rolled,
                error: Some(format!("Gagal menulis baris {from_row}–{to_row}: {e}")),
            });
        }
        let aff = tgt.affected_rows();
        rows_written += if write_mode == "UPSERT" { chunk.len() as u64 } else { aff };
        if write_mode == "INSERT_IGNORE" {
            rows_skipped += chunk.len() as u64 - aff.min(chunk.len() as u64);
        }
        let done = (bi * per_batch + chunk.len()) as u64;
        progress(transfer::Progress {
            job: "import_tabular".into(),
            stage: "transfer".into(),
            done,
            total: total as u64,
            message: format!("Menulis {done}/{total} baris…"),
        });
    }

    if req.atomic {
        tgt.query_drop("COMMIT").map_err(db::err)?;
    }

    // Pastikan tidak ada dead code warning jika lit tidak terpakai di sini
    let _ = lit("");
    Ok(TabularImportResult {
        ok: true,
        rows_read: total,
        rows_written,
        rows_skipped,
        duration_ms: t0.elapsed().as_millis(),
        rolled_back: false,
        error: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_parse_and_write_roundtrip() {
        let sample = "\u{FEFF}kode;nama;catatan\r\n001;\"Budi, S.\";\"baris 1\nbaris 2\"\r\n002;\"Ani \"\"Pro\"\"\";\r\n";
        assert_eq!(detect_csv_delimiter(sample), ';');
        let parsed = parse_csv(sample, ';');
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0], vec!["kode", "nama", "catatan"]);
        assert_eq!(parsed[1], vec!["001", "Budi, S.", "baris 1\nbaris 2"]);
        assert_eq!(parsed[2], vec!["002", "Ani \"Pro\"", ""]);

        let tmp = std::env::temp_dir().join("ads_test_csv_rt.csv");
        let path = tmp.to_string_lossy().into_owned();
        let cols = vec!["kode".into(), "nama".into()];
        let rows = vec![vec![Some("001".into()), Some("Budi, S.\nII".into())], vec![None, Some("Tanpa\"Kutip".into())]];
        write_csv_file(&path, &cols, &rows, ';', true).unwrap();
        let raw = fs::read_to_string(&tmp).unwrap();
        assert!(raw.starts_with('\u{FEFF}'));
        let reparsed = parse_csv(&raw, detect_csv_delimiter(&raw));
        assert_eq!(reparsed[1], vec!["001", "Budi, S.\nII"]);
        assert_eq!(reparsed[2], vec!["", "Tanpa\"Kutip"]);
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn xlsx_write_and_read_roundtrip() {
        let tmp = std::env::temp_dir().join("ads_test_xlsx_rt.xlsx");
        let path = tmp.to_string_lossy().into_owned();
        let mut cols: Vec<String> = (0..28).map(|i| format!("kol_{i}")).collect();
        cols[0] = "nip".into();
        cols[1] = "nilai".into();
        cols[2] = "ket".into();
        let mut row1: Vec<Option<String>> = vec![None; 28];
        row1[0] = Some("00123".into());
        row1[1] = Some("1500.25".into());
        row1[2] = Some("A & B <tag> 'q'".into());
        row1[27] = Some("ujung AB".into());
        write_xlsx_file(&path, "Sheet/Uji", &cols, &[row1]).unwrap();

        let wb = read_xlsx_workbook(&path, "").unwrap();
        assert_eq!(wb.sheets, vec!["SheetUji"]);
        assert_eq!(wb.rows.len(), 2);
        assert_eq!(wb.rows[0][0], "nip");
        assert_eq!(wb.rows[0][27], "kol_27");
        assert_eq!(wb.rows[1][0], "00123");
        assert_eq!(wb.rows[1][1], "1500.25");
        assert_eq!(wb.rows[1][2], "A & B <tag> 'q'");
        assert_eq!(wb.rows[1][27], "ujung AB");
        assert_eq!(wb.rows[1][5], "");
        let _ = fs::remove_file(&tmp);
    }

    #[test]
    fn xlsx_shared_strings_and_sparse_cells() {
        let sst_xml = r#"<?xml version="1.0" encoding="UTF-8"?><sst xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><si><t>Pertama</t></si><si><r><t>Kedua </t></r><r><t>Rich</t></r></si></sst>"#;
        let sheet_xml = r#"<?xml version="1.0" encoding="UTF-8"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="C1" t="s"><v>1</v></c></row><row r="2"><c r="A2" t="b"><v>1</v></c><c r="B2" t="n"><v>42</v></c><c r="D2" t="inlineStr"><is><t>Halo</t></is></c></row></sheetData></worksheet>"#;
        let sst = parse_shared_strings(sst_xml);
        let rows = parse_sheet_xml(sheet_xml, &sst);
        assert_eq!(rows[0], vec!["Pertama", "", "Kedua Rich", ""]);
        assert_eq!(rows[1], vec!["1", "42", "", "Halo"]);
        assert_eq!(col_letters(0), "A");
        assert_eq!(col_letters(25), "Z");
        assert_eq!(col_letters(26), "AA");
        assert_eq!(col_index("AB12"), Some(27));
    }
}
