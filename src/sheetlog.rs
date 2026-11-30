//! The Sheet Log: every sheet of a project (rows) against every issue
//! (columns), like a drawing log kept in Excel. Each cell says what that
//! issue did to that sheet: first issued, added, changed (how many changes,
//! the deltas clouded, changes left unclouded), reissued unchanged,
//! removed, or not in that issue. Pure logic, testable anywhere.

use crate::project::{Change, Project};
use crate::sheets::{discipline, natural_key, normalize};

#[derive(Clone, Debug, PartialEq)]
pub enum Cell {
    /// Not part of this issue.
    Absent,
    /// In the first issue (nothing to compare with).
    Issued,
    /// New in this issue.
    New,
    /// In this issue, compared with its previous version.
    Changed { changes: usize, deltas: Vec<String>, unclouded: usize, renamed: bool },
    /// In this issue with no drawing change.
    Same { renamed: bool },
    /// In this issue, but its comparison isn't done yet.
    Pending,
    /// Dropped by this (full) set.
    Removed,
}

impl Cell {
    /// Short text for a cell, as in the Excel export.
    pub fn text(&self) -> String {
        match self {
            Cell::Absent => String::new(),
            Cell::Issued => "issued".into(),
            Cell::New => "new".into(),
            Cell::Pending => "issued".into(),
            Cell::Removed => "removed".into(),
            Cell::Same { renamed } => if *renamed { "renamed".into() } else { "same".into() },
            Cell::Changed { changes, deltas, unclouded, renamed } => {
                let mut s = format!("{changes} change{}", if *changes == 1 { "" } else { "s" });
                if !deltas.is_empty() {
                    s.push_str(&format!(" \u{0394}{}", deltas.join(",")));
                }
                if *unclouded > 0 {
                    s.push_str(&format!(" ({unclouded} not clouded)"));
                }
                if *renamed {
                    s.push_str(" renamed");
                }
                s
            }
        }
    }
    /// Counts as a revision of the sheet (for "changed only" and Latest).
    pub fn revised(&self) -> bool {
        matches!(self, Cell::Changed { .. } | Cell::New)
    }
}

#[derive(Clone, Debug)]
pub struct Row {
    /// Sheet number as shown (newest spelling).
    pub number: String,
    pub title: String,
    /// Discipline letter (G, A, S, M, E, P…).
    pub discipline: Option<char>,
    /// One per issue, in `SheetLog::issues` order.
    pub cells: Vec<Cell>,
}

impl Row {
    /// Index of the newest issue that revised this sheet.
    pub fn latest(&self) -> Option<usize> {
        self.cells.iter().rposition(|c| c.revised() || matches!(c, Cell::Issued))
    }
}

#[derive(Clone, Debug, Default)]
pub struct SheetLog {
    /// Issue ids, oldest first (the columns).
    pub issues: Vec<u64>,
    pub rows: Vec<Row>,
}

/// Build the log from the project's issues, registers and reports.
pub fn build(p: &Project) -> SheetLog {
    let issues: Vec<u64> = p.issues.iter().map(|i| i.id).collect();
    let mut rows: Vec<Row> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    let row_of = |key: &str, keys: &mut Vec<String>, rows: &mut Vec<Row>, number: &str| -> usize {
        match keys.iter().position(|k| k == key) {
            Some(i) => i,
            None => {
                keys.push(key.to_string());
                rows.push(Row { number: number.to_string(), title: String::new(), discipline: discipline(number), cells: vec![Cell::Absent; issues.len()] });
                rows.len() - 1
            }
        }
    };
    for (col, iss) in p.issues.iter().enumerate() {
        let first = col == 0;
        for ch in p.register(iss.id) {
            let sh = ch.sheet();
            let Some(number) = sh.number.clone() else { continue }; // unnumbered pages are flagged elsewhere
            let key = normalize(&number);
            let r = row_of(&key, &mut keys, &mut rows, &number);
            rows[r].number = number;
            if let Some(t) = &sh.title {
                rows[r].title = t.clone();
            }
            let diff = iss.report.as_ref().and_then(|rep| rep.sheets.iter().find(|d| d.new == *sh));
            let uses_clouds = iss.report.as_ref().is_some_and(|r| r.uses_clouds());
            let renamed = matches!(ch, Change::Renamed { .. });
            rows[r].cells[col] = match (&ch, diff) {
                (Change::Removed(_), _) => Cell::Removed,
                (Change::Added(_), _) if first => Cell::Issued,
                (Change::Added(_), _) => Cell::New,
                (_, Some(d)) => {
                    let n = d.design_changes().count();
                    if n == 0 {
                        Cell::Same { renamed }
                    } else {
                        Cell::Changed {
                            changes: n,
                            deltas: d.deltas(),
                            unclouded: if uses_clouds { d.changes.iter().filter(|c| c.unclouded()).count() } else { 0 },
                            renamed,
                        }
                    }
                }
                (_, None) => Cell::Pending,
            };
        }
    }
    rows.sort_by_key(|r| (discipline_order(r.discipline), natural_key(&r.number)));
    SheetLog { issues, rows }
}

/// Usual order of disciplines in a set; anything else after, alphabetically.
fn discipline_order(d: Option<char>) -> (usize, char) {
    // US National CAD Standard order.
    const ORDER: &str = "GHVBCLSAIQFPDMEWTRXZO";
    match d {
        Some(c) => (ORDER.find(c).unwrap_or(ORDER.len()), c),
        None => (ORDER.len() + 1, ' '),
    }
}

/// Write the log as an Excel sheet: sheet number and title, then one
/// column per issue (name and date in the header), then Latest.
pub fn write_xlsx(path: &std::path::Path, title: &str, p: &Project, log: &SheetLog) -> Result<(), rust_xlsxwriter::XlsxError> {
    use rust_xlsxwriter::{Color, Format, FormatAlign, FormatBorder, Workbook};
    let mut wb = Workbook::new();
    let ws = wb.add_worksheet().set_name("Sheet Log")?;
    let header = Format::new().set_bold().set_font_color(Color::White).set_background_color(Color::RGB(0xC62828)).set_align(FormatAlign::Center).set_text_wrap().set_border(FormatBorder::Thin);
    let changed = Format::new().set_background_color(Color::RGB(0xFDEBD3));
    let warn = Format::new().set_background_color(Color::RGB(0xFFE08A));
    let new = Format::new().set_background_color(Color::RGB(0xDFF2DF));
    let gone = Format::new().set_font_color(Color::RGB(0xC62828));
    let group = Format::new().set_bold().set_background_color(Color::RGB(0xEEEEEE));
    ws.write_with_format(0, 0, title, &Format::new().set_bold().set_font_size(14))?;
    ws.write_with_format(2, 0, "Sheet", &header)?;
    ws.write_with_format(2, 1, "Title", &header)?;
    for (k, id) in log.issues.iter().enumerate() {
        let Some(i) = p.issue(*id) else { continue };
        ws.write_with_format(2, 2 + k as u16, format!("{}\n{}\n{}", i.short_kind(), i.name, i.date), &header)?;
    }
    let latest_col = 2 + log.issues.len() as u16;
    ws.write_with_format(2, latest_col, "Latest", &header)?;
    ws.set_row_height(2, 48)?;
    let mut r = 3u32;
    let mut last_disc = None;
    for row in &log.rows {
        if row.discipline != last_disc {
            ws.write_with_format(r, 0, row.discipline.map(|d| d.to_string()).unwrap_or_else(|| "Other".into()), &group)?;
            r += 1;
            last_disc = row.discipline;
        }
        ws.write(r, 0, &row.number)?;
        ws.write(r, 1, &row.title)?;
        for (k, c) in row.cells.iter().enumerate() {
            let t = c.text();
            if t.is_empty() {
                continue;
            }
            let col = 2 + k as u16;
            match c {
                Cell::Changed { unclouded, .. } if *unclouded > 0 => ws.write_with_format(r, col, t, &warn)?,
                Cell::Changed { .. } => ws.write_with_format(r, col, t, &changed)?,
                Cell::New => ws.write_with_format(r, col, t, &new)?,
                Cell::Removed => ws.write_with_format(r, col, t, &gone)?,
                _ => ws.write(r, col, t)?,
            };
        }
        if let Some(i) = row.latest().and_then(|k| p.issue(log.issues[k])) {
            ws.write(r, latest_col, i.short_kind())?;
        }
        r += 1;
    }
    ws.set_column_width(0, 12)?;
    ws.set_column_width(1, 36)?;
    for k in 0..=log.issues.len() as u16 {
        ws.set_column_width(2 + k, 14)?;
    }
    ws.set_freeze_panes(3, 2)?;
    wb.save(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{ChangeBox, IssueKind, IssueReport, Phase, SheetDiff, SheetRef};
    use std::path::Path;

    fn sh(file: &str, page: u32, n: &str) -> SheetRef {
        SheetRef { file: file.into(), page, number: Some(n.into()), title: Some(format!("Title {n}")), manual: false, skip: false, from: crate::project::NumSource::Unknown }
    }

    #[test]
    fn log_rows_and_cells() {
        let mut p = Project::new("Job");
        let f = Path::new("C:/job");
        let bid = p.add_issue_kind(f, "Bid Set", "2022-11-10", Phase::Bid, IssueKind::Set, vec![]);
        let d1 = p.add_issue_kind(f, "Delta 1", "2022-11-28", Phase::Other, IssueKind::Delta, vec![]);
        let cs = p.add_issue_kind(f, "Construction Set", "2023-12-26", Phase::CD, IssueKind::Set, vec![]);
        let set = |p: &mut Project, id: u64, v: Vec<SheetRef>| p.issues.iter_mut().find(|i| i.id == id).unwrap().sheets = v;
        set(&mut p, bid, vec![sh("bid.pdf", 0, "A-101"), sh("bid.pdf", 1, "G-101"), sh("bid.pdf", 2, "A-201")]);
        set(&mut p, d1, vec![sh("d1.pdf", 0, "A-101"), sh("d1.pdf", 1, "A-102")]);
        set(&mut p, cs, vec![sh("cs.pdf", 0, "G-101"), sh("cs.pdf", 1, "A-101"), sh("cs.pdf", 2, "A-102")]);
        // Delta 1 changed A-101 (clouded, delta 1, one change unclouded).
        let d = SheetDiff {
            new: sh("d1.pdf", 0, "A-101"),
            old: sh("bid.pdf", 0, "A-101"),
            shift: (0.0, 0.0),
            changes: vec![
                ChangeBox { rect: [0.0; 4], added: 9, removed: 0, clouded: Some(true), title_block: false },
                ChangeBox { rect: [0.0; 4], added: 3, removed: 0, clouded: Some(false), title_block: false },
            ],
            clouds: vec![crate::clouds::Cloud { rect: [0.0; 4], tag: Some("1".into()), outline: vec![] }],
            empty_clouds: vec![],
            carried: Default::default(),
        };
        p.issues.iter_mut().find(|i| i.id == d1).unwrap().report = Some(IssueReport { against: bid, sheets: vec![d], failed: vec![] });
        let log = build(&p);
        assert_eq!(log.issues, vec![bid, d1, cs]);
        // G first, then A in order.
        let order: Vec<&str> = log.rows.iter().map(|r| r.number.as_str()).collect();
        assert_eq!(order, vec!["G-101", "A-101", "A-102", "A-201"]);
        let a101 = &log.rows[1];
        assert_eq!(a101.cells[0], Cell::Issued);
        assert_eq!(a101.cells[1], Cell::Changed { changes: 2, deltas: vec!["1".into()], unclouded: 1, renamed: false });
        assert_eq!(a101.cells[2], Cell::Pending); // the set's comparison isn't done
        assert_eq!(a101.latest(), Some(1)); // the newest revision is delta 1
        let a102 = &log.rows[2];
        assert_eq!((a102.cells[0].clone(), a102.cells[1].clone()), (Cell::Absent, Cell::New));
        // The construction set dropped A-201; the delta (partial) didn't.
        let a201 = &log.rows[3];
        assert_eq!((a201.cells[1].clone(), a201.cells[2].clone()), (Cell::Absent, Cell::Removed));
        assert_eq!(a101.cells[1].text(), "2 changes \u{0394}1 (1 not clouded)");
        let out = std::env::temp_dir().join("redbeam-sheetlog-test.xlsx");
        write_xlsx(&out, "Job sheet log", &p, &log).unwrap();
        assert!(std::fs::metadata(&out).unwrap().len() > 1000);
    }
}
