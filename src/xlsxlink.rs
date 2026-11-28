//! Live link to your own estimate workbook: Red-Beam updates an existing
//! .xlsx in place, without touching anything else in it.
//! * A sheet named "Red-Beam" holds the current quantities table (it's
//!   created the first time and replaced on each update), so your
//!   template's formulas can point at it.
//! * Any cell you've named `RB_<Group>_<Quantity>` (Formulas > Define
//!   Name in Excel), e.g. `RB_Drywall_SF` or `RB_Total_COST`, gets that
//!   value directly.
//!
//! Excel recalculates everything when the file is next opened. Works on
//! the file's XML directly; pure Rust, testable anywhere.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::Path;

/// A cell of the quantities table.
#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    Text(String),
    Num(f64),
    Empty,
}

#[derive(Debug, Default, PartialEq)]
pub struct Report {
    /// Named cells filled.
    pub filled: Vec<String>,
    /// `RB_` names in the workbook that Red-Beam has no value for.
    pub unknown: Vec<String>,
    /// The Red-Beam sheet was created (false: replaced).
    pub sheet_created: bool,
}

/// `Drywall Ceiling` -> `Drywall_Ceiling` (Excel names: letters, digits, _).
pub fn name_part(s: &str) -> String {
    let mut out: String = s.trim().chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
    while out.contains("__") {
        out = out.replace("__", "_");
    }
    out.trim_matches('_').to_string()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A1-style column letters (0 = A).
fn col_name(c: u32) -> String {
    let mut c = c + 1;
    let mut s = String::new();
    while c > 0 {
        let r = (c - 1) % 26;
        s.insert(0, (b'A' + r as u8) as char);
        c = (c - 1) / 26;
    }
    s
}

/// "C5" -> (col 2, row 5).
fn parse_ref(r: &str) -> Option<(u32, u32)> {
    let r = r.replace('$', "");
    let split = r.find(|c: char| c.is_ascii_digit())?;
    let (letters, digits) = r.split_at(split);
    if letters.is_empty() {
        return None;
    }
    let mut c = 0u32;
    for ch in letters.chars() {
        if !ch.is_ascii_alphabetic() {
            return None;
        }
        c = c * 26 + (ch.to_ascii_uppercase() as u32 - 'A' as u32 + 1);
    }
    Some((c - 1, digits.parse().ok()?))
}

fn fmt_num(v: f64) -> String {
    if v.is_finite() {
        format!("{v}")
    } else {
        "0".into()
    }
}

/// The XML of the "Red-Beam" sheet.
pub fn sheet_xml(table: &[Vec<Cell>]) -> String {
    let mut x = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>",
    );
    for (r, row) in table.iter().enumerate() {
        x.push_str(&format!("<row r=\"{}\">", r + 1));
        for (c, cell) in row.iter().enumerate() {
            let at = format!("{}{}", col_name(c as u32), r + 1);
            match cell {
                Cell::Text(t) => x.push_str(&format!("<c r=\"{at}\" t=\"inlineStr\"><is><t>{}</t></is></c>", esc(t))),
                Cell::Num(v) => x.push_str(&format!("<c r=\"{at}\"><v>{}</v></c>", fmt_num(*v))),
                Cell::Empty => {}
            }
        }
        x.push_str("</row>");
    }
    x.push_str("</sheetData></worksheet>");
    x
}

/// Value of attribute `name` in a start tag.
fn attr<'a>(tag: &'a str, name: &str) -> Option<&'a str> {
    let key = format!(" {name}=\"");
    let i = tag.find(&key)? + key.len();
    let j = tag[i..].find('"')? + i;
    Some(&tag[i..j])
}

/// End index (exclusive) of the element starting at `start` with tag
/// name `name` (handles `<x/>` and `<x>...</x>`, no nesting of the same
/// name).
fn element_end(xml: &str, start: usize, name: &str) -> Option<usize> {
    let gt = xml[start..].find('>')? + start;
    if xml[..gt].ends_with('/') {
        return Some(gt + 1);
    }
    let close = format!("</{name}>");
    Some(xml[gt..].find(&close)? + gt + close.len())
}

/// Set cell `col,row` of a worksheet's XML to a number, keeping its style.
pub fn set_cell(xml: &str, col: u32, row: u32, value: f64) -> Result<String, String> {
    let at = format!("{}{}", col_name(col), row);
    let new_cell = |style: Option<&str>| match style {
        Some(s) => format!("<c r=\"{at}\" s=\"{s}\"><v>{}</v></c>", fmt_num(value)),
        None => format!("<c r=\"{at}\"><v>{}</v></c>", fmt_num(value)),
    };
    // Make sure there's a <sheetData> with content to work in.
    let mut xml = xml.to_string();
    if let Some(i) = xml.find("<sheetData/>") {
        xml.replace_range(i..i + "<sheetData/>".len(), "<sheetData></sheetData>");
    }
    let sd = xml.find("<sheetData").ok_or("no sheetData")?;
    let sd_open_end = xml[sd..].find('>').ok_or("bad sheetData")? + sd + 1;
    let sd_close = xml.find("</sheetData>").ok_or("bad sheetData")?;
    // Find the row, or where it goes.
    let mut pos = sd_open_end;
    let mut insert_row_at = sd_close;
    while let Some(off) = xml[pos..sd_close].find("<row") {
        let rs = pos + off;
        let re = element_end(&xml, rs, "row").ok_or("bad row")?;
        let tag_end = xml[rs..].find('>').ok_or("bad row")? + rs;
        let r: u32 = attr(&xml[rs..=tag_end], "r").and_then(|v| v.parse().ok()).unwrap_or(0);
        if r == row {
            // Self-closing row: open it up.
            if xml[..tag_end].ends_with('/') {
                let open = xml[rs..tag_end - 1].to_string() + ">";
                let replacement = format!("{open}{}</row>", new_cell(None));
                xml.replace_range(rs..re, &replacement);
                return Ok(xml);
            }
            let inner_start = tag_end + 1;
            let inner_end = re - "</row>".len();
            // Find the cell, or where it goes.
            let mut p = inner_start;
            let mut insert_at = inner_end;
            while let Some(o) = xml[p..inner_end].find("<c ") {
                let cs = p + o;
                let ce = element_end(&xml, cs, "c").ok_or("bad cell")?;
                let ctag_end = xml[cs..].find('>').ok_or("bad cell")? + cs;
                let ctag = &xml[cs..=ctag_end];
                let (cc, _) = attr(ctag, "r").and_then(parse_ref).unwrap_or((u32::MAX, row));
                if cc == col {
                    let style = attr(ctag, "s").map(|s| s.to_string());
                    xml.replace_range(cs..ce, &new_cell(style.as_deref()));
                    return Ok(xml);
                }
                if cc > col {
                    insert_at = cs;
                    break;
                }
                p = ce;
            }
            xml.insert_str(insert_at, &new_cell(None));
            return Ok(xml);
        }
        if r > row {
            insert_row_at = rs;
            break;
        }
        pos = re;
    }
    xml.insert_str(insert_row_at, &format!("<row r=\"{row}\">{}</row>", new_cell(None)));
    Ok(xml)
}

/// Drop cached results of formula cells (`<f>..</f><v>..</v>`), so every
/// spreadsheet app recalculates them from the new values on open.
pub fn strip_cached(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(i) = rest.find("</f>") {
        let (head, tail) = rest.split_at(i + 4);
        out.push_str(head);
        rest = tail;
        if rest.starts_with("<v>") {
            if let Some(e) = rest.find("</v>") {
                rest = &rest[e + 4..];
            }
        } else if rest.starts_with("<v/>") {
            rest = &rest[4..];
        }
    }
    out.push_str(rest);
    out
}

/// Defined names of the workbook: (name, sheet, cell ref) for single cells.
fn defined_names(workbook: &str) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(o) = workbook[pos..].find("<definedName ") {
        let s = pos + o;
        let Some(e) = element_end(workbook, s, "definedName") else { break };
        let el = &workbook[s..e];
        pos = e;
        let Some(tag_end) = el.find('>') else { continue };
        let Some(name) = attr(&el[..=tag_end], "name") else { continue };
        let Some(body_end) = el.rfind("</definedName>") else { continue };
        let body = el[tag_end + 1..body_end].trim().trim_start_matches('=');
        let Some((sheet, cell)) = body.rsplit_once('!') else { continue };
        let sheet = sheet.trim_matches('\'').replace("''", "'").replace("&amp;", "&");
        if cell.contains(':') {
            continue; // ranges aren't single cells
        }
        out.push((name.to_string(), sheet, cell.to_string()));
    }
    out
}

/// Sheets: (name, relationship id).
fn sheets(workbook: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(o) = workbook[pos..].find("<sheet ") {
        let s = pos + o;
        let Some(e) = workbook[s..].find('>') else { break };
        let tag = &workbook[s..=s + e];
        pos = s + e;
        if let (Some(n), Some(id)) = (attr(tag, "name"), attr(tag, "r:id")) {
            out.push((n.replace("&amp;", "&").replace("&apos;", "'"), id.to_string()));
        }
    }
    out
}

/// Relationship id -> target, from workbook.xml.rels.
fn rels(xml: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut pos = 0;
    while let Some(o) = xml[pos..].find("<Relationship ") {
        let s = pos + o;
        let Some(e) = xml[s..].find('>') else { break };
        let tag = &xml[s..=s + e];
        pos = s + e;
        if let (Some(id), Some(t)) = (attr(tag, "Id"), attr(tag, "Target")) {
            out.insert(id.to_string(), t.to_string());
        }
    }
    out
}

fn part_path(target: &str) -> String {
    let t = target.trim_start_matches('/');
    if t.starts_with("xl/") {
        t.to_string()
    } else {
        format!("xl/{t}")
    }
}

/// Update `path` in place: the "Red-Beam" sheet becomes `table`, and named
/// cells `RB_...` get the values in `named` (keys compared ignoring case).
pub fn update(path: &Path, sheet_name: &str, table: &[Vec<Cell>], named: &BTreeMap<String, f64>) -> Result<Report, String> {
    let file = std::fs::File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("not an Excel workbook (.xlsx): {e}"))?;
    let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        let name = f.name().map_err(|e| e.to_string())?.to_string();
        parts.push((name, buf));
    }
    drop(zip);
    let get = |parts: &Vec<(String, Vec<u8>)>, name: &str| parts.iter().find(|(n, _)| n == name).map(|(_, b)| String::from_utf8_lossy(b).into_owned());
    let mut workbook = get(&parts, "xl/workbook.xml").ok_or("workbook.xml missing")?;
    let mut wb_rels = get(&parts, "xl/_rels/workbook.xml.rels").ok_or("workbook rels missing")?;
    let mut types = get(&parts, "[Content_Types].xml").ok_or("content types missing")?;
    let set = |parts: &mut Vec<(String, Vec<u8>)>, name: &str, data: String| match parts.iter_mut().find(|(n, _)| n == name) {
        Some(p) => p.1 = data.into_bytes(),
        None => parts.push((name.to_string(), data.into_bytes())),
    };
    let mut report = Report::default();

    // 1. The Red-Beam sheet.
    let sheet_list = sheets(&workbook);
    let rel_map = rels(&wb_rels);
    let xml = sheet_xml(table);
    match sheet_list.iter().find(|(n, _)| n.eq_ignore_ascii_case(sheet_name)) {
        Some((_, id)) => {
            let target = rel_map.get(id).ok_or("sheet relationship missing")?;
            set(&mut parts, &part_path(target), xml);
        }
        None => {
            let mut n = 1;
            while parts.iter().any(|(p, _)| *p == format!("xl/worksheets/sheet{n}.xml")) {
                n += 1;
            }
            let mut rid = rel_map.len() + 1;
            while rel_map.contains_key(&format!("rId{rid}")) {
                rid += 1;
            }
            let sheet_id = {
                let mut max = 0u32;
                let mut pos = 0;
                while let Some(o) = workbook[pos..].find("sheetId=\"") {
                    let s = pos + o + 9;
                    let e = workbook[s..].find('"').unwrap_or(0) + s;
                    max = max.max(workbook[s..e].parse().unwrap_or(0));
                    pos = e;
                }
                max + 1
            };
            set(&mut parts, &format!("xl/worksheets/sheet{n}.xml"), xml);
            let rel = format!(
                "<Relationship Id=\"rId{rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"
            );
            let close = wb_rels.rfind("</Relationships>").ok_or("bad workbook rels")?;
            wb_rels.insert_str(close, &rel);
            let entry = format!("<sheet name=\"{}\" sheetId=\"{sheet_id}\" r:id=\"rId{rid}\"/>", esc(sheet_name));
            let close = workbook.find("</sheets>").ok_or("bad workbook.xml")?;
            workbook.insert_str(close, &entry);
            let ov = format!(
                "<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
            );
            let close = types.rfind("</Types>").ok_or("bad content types")?;
            types.insert_str(close, &ov);
            report.sheet_created = true;
        }
    }

    // 2. Named cells.
    let lower: BTreeMap<String, f64> = named.iter().map(|(k, v)| (k.to_lowercase(), *v)).collect();
    let rel_map = rels(&wb_rels);
    let sheet_list = sheets(&workbook);
    for (name, sheet, cell) in defined_names(&workbook) {
        if !name.to_lowercase().starts_with("rb_") {
            continue;
        }
        let Some(v) = lower.get(&name.to_lowercase()) else {
            report.unknown.push(name);
            continue;
        };
        let Some((col, row)) = parse_ref(&cell) else { continue };
        let Some(target) = sheet_list.iter().find(|(n, _)| *n == sheet).and_then(|(_, id)| rel_map.get(id)) else { continue };
        let part = part_path(target);
        let Some(xml) = get(&parts, &part) else { continue };
        let xml = set_cell(&xml, col, row, *v)?;
        set(&mut parts, &part, xml);
        report.filled.push(name);
    }

    // 3. Clear cached formula results in every worksheet.
    for (name, data) in parts.iter_mut() {
        if name.starts_with("xl/worksheets/") && name.ends_with(".xml") {
            let x = String::from_utf8_lossy(data).into_owned();
            if x.contains("</f>") {
                *data = strip_cached(&x).into_bytes();
            }
        }
    }
    // Recalculate everything on open; drop the calculation chain
    //    (it may list cells that are now plain values).
    if let Some(i) = workbook.find("<calcPr") {
        let e = workbook[i..].find("/>").map(|e| e + i).unwrap_or(i + 7);
        if !workbook[i..e].contains("fullCalcOnLoad") {
            workbook.insert_str(e, " fullCalcOnLoad=\"1\"");
        }
    } else if let Some(i) = workbook.find("</workbook>") {
        workbook.insert_str(i, "<calcPr fullCalcOnLoad=\"1\"/>");
    }
    parts.retain(|(n, _)| n != "xl/calcChain.xml");
    if let Some(s) = types.find("<Override PartName=\"/xl/calcChain.xml\"") {
        if let Some(e) = types[s..].find("/>") {
            types.replace_range(s..s + e + 2, "");
        }
    }
    if let Some(s) = wb_rels.find("calcChain.xml") {
        if let (Some(a), Some(b)) = (wb_rels[..s].rfind("<Relationship "), wb_rels[s..].find("/>")) {
            wb_rels.replace_range(a..s + b + 2, "");
        }
    }
    set(&mut parts, "xl/workbook.xml", workbook);
    set(&mut parts, "xl/_rels/workbook.xml.rels", wb_rels);
    set(&mut parts, "[Content_Types].xml", types);

    // 4. Write a new file next to it, then swap it in.
    let tmp = path.with_extension("xlsx.redbeam-tmp");
    {
        let f = std::fs::File::create(&tmp).map_err(|e| format!("cannot write next to {}: {e}", path.display()))?;
        let mut w = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, data) in &parts {
            w.start_file(name.as_str(), opts).map_err(|e| e.to_string())?;
            w.write_all(data).map_err(|e| e.to_string())?;
        }
        w.finish().map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("cannot replace {} (is it open in Excel? Close it and try again): {e}", path.display())
    })?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_cells_in_place() {
        let xml = r#"<worksheet><sheetData><row r="2"><c r="A2" t="s"><v>0</v></c><c r="C2" s="4"><f>A1*2</f><v>8</v></c></row><row r="5"/></sheetData></worksheet>"#;
        // Replace an existing cell, keeping its style, dropping its formula.
        let x = set_cell(xml, 2, 2, 123.5).unwrap();
        assert!(x.contains(r#"<c r="C2" s="4"><v>123.5</v></c>"#), "{x}");
        assert!(!x.contains("<f>"));
        // New cell in an existing row, in column order.
        let x = set_cell(&x, 1, 2, 7.0).unwrap();
        assert!(x.contains(r#"<c r="A2" t="s"><v>0</v></c><c r="B2"><v>7</v></c><c r="C2""#), "{x}");
        // A self-closing row; a new row between; a row after the end.
        let x = set_cell(&x, 0, 5, 1.0).unwrap();
        assert!(x.contains(r#"<row r="5"><c r="A5"><v>1</v></c></row>"#), "{x}");
        let x = set_cell(&x, 3, 3, 2.0).unwrap();
        assert!(x.find(r#"<row r="3">"#).unwrap() < x.find(r#"<row r="5">"#).unwrap());
        let x = set_cell(&x, 0, 9, 3.0).unwrap();
        assert!(x.find(r#"<row r="9">"#).unwrap() > x.find(r#"<row r="5">"#).unwrap());
        assert_eq!(set_cell("<worksheet><sheetData/></worksheet>", 0, 1, 4.0).unwrap(), r#"<worksheet><sheetData><row r="1"><c r="A1"><v>4</v></c></row></sheetData></worksheet>"#);
        assert_eq!(parse_ref("$AB$12"), Some((27, 12)));
        assert_eq!(strip_cached(r#"<c r="B1"><f>A1*2</f><v>8</v></c><c r="C1"><v>3</v></c>"#), r#"<c r="B1"><f>A1*2</f></c><c r="C1"><v>3</v></c>"#);
        assert_eq!(name_part("Drywall  Ceiling (Type X)"), "Drywall_Ceiling_Type_X");
    }

    #[test]
    fn updates_a_real_workbook() {
        use rust_xlsxwriter::{Formula, Workbook};
        let dir = std::env::temp_dir().join(format!("rb-link-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("estimate.xlsx");
        let mut wb = Workbook::new();
        let ws = wb.add_worksheet();
        ws.set_name("Estimate").unwrap();
        ws.write_string(0, 0, "Drywall SF").unwrap();
        ws.write_number(0, 2, 0.0).unwrap();
        ws.write_string(1, 0, "Cost").unwrap();
        ws.write_formula(1, 2, Formula::new("=C1*3.25")).unwrap();
        ws.write_string(2, 0, "From the Red-Beam sheet").unwrap();
        ws.write_formula(2, 2, Formula::new("='Red-Beam'!B2")).unwrap();
        wb.define_name("RB_Drywall_SF", "=Estimate!$C$1").unwrap();
        wb.define_name("RB_Paint_SF", "=Estimate!$C$4").unwrap();
        wb.save(&p).unwrap();

        let table = vec![vec![Cell::Text("Group".into()), Cell::Text("SF".into())], vec![Cell::Text("Drywall".into()), Cell::Num(960.0)]];
        let named: BTreeMap<String, f64> = [("rb_drywall_sf".to_string(), 960.0)].into_iter().collect();
        let r = update(&p, "Red-Beam", &table, &named).unwrap();
        assert!(r.sheet_created);
        assert_eq!(r.filled, vec!["RB_Drywall_SF".to_string()]);
        assert_eq!(r.unknown, vec!["RB_Paint_SF".to_string()]);
        // A second update replaces the sheet rather than adding another.
        let r2 = update(&p, "Red-Beam", &table, &named).unwrap();
        assert!(!r2.sheet_created);
        let mut z = zip::ZipArchive::new(std::fs::File::open(&p).unwrap()).unwrap();
        let mut wbx = String::new();
        z.by_name("xl/workbook.xml").unwrap().read_to_string(&mut wbx).unwrap();
        assert_eq!(wbx.matches("name=\"Red-Beam\"").count(), 1, "{wbx}");
        assert!(wbx.contains("fullCalcOnLoad"));
        if let Ok(keep) = std::env::var("RB_KEEP_LINK") {
            let _ = std::fs::copy(&p, keep);
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}
