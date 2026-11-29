//! The Markups tab (Bluebeam's Markups List): every markup with a filter
//! bar (sheets, status, author, type, sort), checkmarks, reply threads,
//! and a summary report (Excel, CSV or PDF).

use std::path::PathBuf;

use super::tools::{item, sep, ExportKind, MenuItem, MenuKind, Prompt, PromptFor, Undo};
use super::{App, ACCENT, BTN_BG, TEXT, TEXT_DIM};
use crate::markup::{date, MKind, Markup, Reply, Status};
use crate::view::RectF;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SortBy {
    #[default]
    Sheet,
    Newest,
    Status,
    Author,
}

/// What the Markups list shows.
#[derive(Clone, Debug, Default)]
pub struct MarkupFilter {
    pub this_sheet: bool,
    pub status: Option<Status>,
    pub hide_checked: bool,
    /// Only open comments past their due date.
    pub overdue: bool,
    /// Only open comments whose drawing changed under them.
    pub may_address: bool,
    pub author: Option<String>,
    pub kind: Option<MKind>,
    pub sort: SortBy,
}

/// Which filter chip a menu belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chip {
    Scope,
    Status,
    Author,
    Kind,
    Sort,
    Report,
}

/// A row of the list.
pub enum Row {
    Header(String),
    Item(u64),
    /// A reply line of the selected markup.
    Reply(u64, usize),
    /// "Reply…" under the selected markup.
    AddReply(u64),
}

const CMD_F: usize = 30_000;
const CMD_REPORT_XLSX: usize = 30_900;
const CMD_REPORT_CSV: usize = 30_901;
const CMD_REPORT_PDF: usize = 30_902;
const CMD_REPLY: usize = 30_903;

fn norm(k: MKind) -> MKind {
    if k == MKind::CloudPoly { MKind::Cloud } else { k }
}

fn author() -> String {
    std::env::var("USERNAME").unwrap_or_default()
}

impl App {
    /// Markups passing the filter, in list order.
    pub(super) fn filtered_markups(&self) -> Vec<&Markup> {
        let f = &self.markup_filter;
        let sheet = self.takeoff_sheet();
        let mut v: Vec<&Markup> = self
            .takeoff
            .markups
            .iter()
            .filter(|m| !f.this_sheet || Some(m.sheet) == sheet)
            .filter(|m| f.status.is_none_or(|s| m.status == s))
            .filter(|m| !(f.hide_checked && m.checked))
            .filter(|m| !f.overdue || m.overdue(&crate::project::today()))
            .filter(|m| !f.may_address || (m.is_open() && self.takeoff.review_markups.contains(&m.id)))
            .filter(|m| f.author.as_ref().is_none_or(|a| &m.author == a))
            .filter(|m| f.kind.is_none_or(|k| norm(m.kind) == k))
            .collect();
        match f.sort {
            SortBy::Sheet => v.sort_by_key(|m| (m.sheet, m.created, m.id)),
            SortBy::Newest => v.sort_by_key(|m| (std::cmp::Reverse(m.created), m.id)),
            SortBy::Status => v.sort_by_key(|m| (m.status as u8, m.sheet, m.id)),
            SortBy::Author => v.sort_by(|a, b| (&a.author, a.sheet, a.id).cmp(&(&b.author, b.sheet, b.id))),
        }
        v
    }

    /// The filter chips at the top of the tab.
    pub(super) fn markup_chips(&self, c: &RectF) -> Vec<(Chip, RectF, String)> {
        let s = self.s();
        let f = &self.markup_filter;
        let labels = [
            (Chip::Scope, if f.this_sheet { "This sheet \u{25BE}".to_string() } else { "All sheets \u{25BE}".to_string() }),
            (
                Chip::Status,
                match (f.status, f.hide_checked) {
                    (Some(st), _) => format!("{} \u{25BE}", st.name()),
                    (None, true) => "Unchecked \u{25BE}".into(),
                    (None, false) => "Any status \u{25BE}".into(),
                },
            ),
            (Chip::Author, f.author.clone().map(|a| format!("{a} \u{25BE}")).unwrap_or_else(|| "Anyone \u{25BE}".into())),
            (Chip::Kind, f.kind.map(|k| format!("{} \u{25BE}", k.name())).unwrap_or_else(|| "Any type \u{25BE}".into())),
            (
                Chip::Sort,
                match f.sort {
                    SortBy::Sheet => "By sheet \u{25BE}",
                    SortBy::Newest => "Newest \u{25BE}",
                    SortBy::Status => "By status \u{25BE}",
                    SortBy::Author => "By author \u{25BE}",
                }
                .into(),
            ),
            (Chip::Report, "Report \u{25BE}".into()),
        ];
        let w = (c.w() - 24.0 * s) / 3.0;
        labels
            .into_iter()
            .enumerate()
            .map(|(i, (chip, label))| {
                let (col, row) = ((i % 3) as f32, (i / 3) as f32);
                let x = c.l + 8.0 * s + col * (w + 4.0 * s);
                let y = c.t + 6.0 * s + row * 30.0 * s;
                (chip, RectF::new(x, y, x + w, y + 26.0 * s), label)
            })
            .collect()
    }

    fn markup_list_top(&self, c: &RectF) -> f32 {
        c.t + 6.0 * self.s() + 2.0 * 30.0 * self.s() + 6.0 * self.s()
    }

    /// Rows of the Markups tab, with their rectangles (scroll applied).
    pub(super) fn markup_rows(&self, c: &RectF, scroll: f32) -> (Vec<(Row, u32, RectF)>, f32) {
        let s = self.s();
        let top = self.markup_list_top(c);
        let mut y = top + 14.0 * s - scroll;
        let mut rows = Vec::new();
        let by_sheet = self.markup_filter.sort == SortBy::Sheet;
        let mut last_sheet = None;
        for m in self.filtered_markups() {
            if by_sheet && last_sheet != Some(m.sheet) {
                let label = self.sheet_label(m.sheet);
                let title = if label.is_empty() { format!("SHEET {}", m.sheet + 1) } else { format!("{}  {label}", m.sheet + 1) };
                rows.push((Row::Header(title), m.sheet, RectF::new(c.l + 8.0 * s, y, c.r - 8.0 * s, y + 22.0 * s)));
                y += 24.0 * s;
                last_sheet = Some(m.sheet);
            }
            rows.push((Row::Item(m.id), m.sheet, RectF::new(c.l + 6.0 * s, y, c.r - 6.0 * s, y + 40.0 * s)));
            y += 44.0 * s;
            if self.selected_markup == Some(m.id) {
                for i in 0..m.replies.len() {
                    rows.push((Row::Reply(m.id, i), m.sheet, RectF::new(c.l + 30.0 * s, y, c.r - 8.0 * s, y + 38.0 * s)));
                    y += 40.0 * s;
                }
                rows.push((Row::AddReply(m.id), m.sheet, RectF::new(c.l + 30.0 * s, y, c.l + 130.0 * s, y + 24.0 * s)));
                y += 30.0 * s;
            }
        }
        (rows, y + scroll - top + 20.0 * s + (top - c.t))
    }

    pub(super) fn paint_markups_tab(&self, c: &RectF, scroll: f32) {
        let s = self.s();
        let (mx, my) = (self.mouse.0 as f32, self.mouse.1 as f32);
        for (_, r, label) in self.markup_chips(c) {
            let hover = self.over_panel(mx, my) && r.contains_pt(mx, my);
            self.fill(&r, if hover { ACCENT } else { BTN_BG }, 1.0);
            self.text(&label, &self.fonts.ui_center, &r, TEXT);
        }
        let top = self.markup_list_top(c);
        let total = self.takeoff.markups.len();
        let shown = self.filtered_markups().len();
        self.text(
            &if shown == total { format!("{total} markups") } else { format!("{shown} of {total} markups shown") },
            &self.fonts.small,
            &RectF::new(c.l + 12.0 * s, top - 6.0 * s, c.r - 8.0 * s, top + 8.0 * s),
            TEXT_DIM,
        );
        let area = RectF::new(c.l, top + 8.0 * s, c.r, c.b);
        unsafe {
            self.gfx.ctx.PushAxisAlignedClip(&super::d2r(&area), windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
        }
        let (rows, _) = self.markup_rows(c, scroll);
        if rows.is_empty() {
            let msg = if total == 0 {
                "No markups yet. Switch the toolbar to Markup (M) and draw clouds, text, callouts, arrows or stamps."
            } else {
                "No markups match the filters."
            };
            self.text(msg, &self.fonts.perf, &RectF::new(c.l + 12.0 * s, top + 14.0 * s, c.r - 8.0 * s, top + 80.0 * s), TEXT_DIM);
        }
        for (row, _, r) in rows {
            if r.b < area.t || r.t > c.b {
                continue;
            }
            match row {
                Row::Header(t) => self.text(&t, &self.fonts.ui, &r, TEXT_DIM),
                Row::Item(id) => {
                    let Some(m) = self.takeoff.markups.iter().find(|m| m.id == id) else { continue };
                    let selected = self.selected_markup == Some(id);
                    let hover = self.over_panel(mx, my) && r.contains_pt(mx, my);
                    if selected || hover {
                        self.fill(&r, if selected { 0x3d2a2a } else { 0x33373d }, 1.0);
                    }
                    // Checkbox.
                    let cb = RectF::new(r.l + 4.0 * s, r.t + 10.0 * s, r.l + 20.0 * s, r.t + 26.0 * s);
                    self.fill(&cb, if m.checked { 0x2e7d32 } else { 0x1b1d20 }, 1.0);
                    if m.checked {
                        self.text("\u{2713}", &self.fonts.label, &cb, 0xffffff);
                    }
                    self.fill(&RectF::new(r.l + 26.0 * s, r.t + 8.0 * s, r.l + 34.0 * s, r.t + 16.0 * s), m.color, 1.0);
                    let color = if m.checked { TEXT_DIM } else { TEXT };
                    self.text(&m.summary(), &self.fonts.ui, &RectF::new(r.l + 40.0 * s, r.t + 1.0 * s, r.r - 84.0 * s, r.t + 21.0 * s), color);
                    let mut sub = m.kind.name().to_string();
                    if !m.author.is_empty() {
                        sub.push_str(&format!(" \u{00B7} {}", m.author));
                    }
                    if m.created > 0 {
                        sub.push_str(&format!(" \u{00B7} {}", date(m.created)));
                    }
                    if !m.replies.is_empty() {
                        sub.push_str(&format!(" \u{00B7} {} repl{}", m.replies.len(), if m.replies.len() == 1 { "y" } else { "ies" }));
                    }
                    let tr = super::comments::tracking_line(m, &crate::project::today());
                    if !tr.is_empty() {
                        sub = format!("{tr} \u{00B7} {sub}");
                    }
                    if m.is_open() && self.takeoff.review_markups.contains(&m.id) {
                        sub = format!("may be addressed \u{00B7} {sub}");
                    }
                    self.text(&sub, &self.fonts.small, &RectF::new(r.l + 40.0 * s, r.t + 20.0 * s, r.r - 84.0 * s, r.b - 2.0 * s), TEXT_DIM);
                    if m.status != Status::None {
                        let chip = RectF::new(r.r - 80.0 * s, r.t + 9.0 * s, r.r - 4.0 * s, r.b - 9.0 * s);
                        let color = match m.status {
                            Status::Accepted | Status::Completed => 0x2e7d32,
                            Status::Rejected => 0xc62828,
                            _ => 0xf57c00,
                        };
                        self.fill(&chip, color, 1.0);
                        self.text(m.status.name(), &self.fonts.label, &chip, 0xffffff);
                    }
                }
                Row::Reply(id, i) => {
                    let Some(rep) = self.takeoff.markups.iter().find(|m| m.id == id).and_then(|m| m.replies.get(i)) else { continue };
                    self.fill(&RectF::new(r.l - 8.0 * s, r.t, r.l - 5.0 * s, r.b), 0x5a5f66, 1.0);
                    let who = if rep.author.is_empty() { "Reply".to_string() } else { rep.author.clone() };
                    self.text(&format!("{who} \u{00B7} {}", date(rep.created)), &self.fonts.small, &RectF::new(r.l, r.t, r.r, r.t + 16.0 * s), TEXT_DIM);
                    self.text(&rep.text.replace('\n', " "), &self.fonts.ui, &RectF::new(r.l, r.t + 15.0 * s, r.r, r.b), TEXT);
                }
                Row::AddReply(_) => {
                    let hover = self.over_panel(mx, my) && r.contains_pt(mx, my);
                    self.fill(&r, if hover { ACCENT } else { BTN_BG }, 1.0);
                    self.text("Reply\u{2026}", &self.fonts.ui_center, &r, TEXT);
                }
            }
        }
        unsafe {
            self.gfx.ctx.PopAxisAlignedClip();
        }
    }

    /// Click in the Markups tab.
    pub(super) fn markups_tab_click(&mut self, c: &RectF, scroll: f32, x: f32, y: f32) {
        if let Some((chip, ..)) = self.markup_chips(c).into_iter().find(|(_, r, _)| r.contains_pt(x, y)) {
            self.pending_menu = Some(MenuKind::MarkupList(chip));
            return;
        }
        let s = self.s();
        let Some((row, sheet, r)) = self.markup_rows(c, scroll).0.into_iter().find(|(row, _, r)| !matches!(row, Row::Header(_)) && r.contains_pt(x, y)) else {
            return;
        };
        match row {
            Row::AddReply(id) => self.ask_reply(id),
            Row::Reply(..) | Row::Header(_) => {}
            Row::Item(id) => {
                // The checkbox toggles; elsewhere selects and goes there.
                if x < r.l + 24.0 * s {
                    self.toggle_checked(id);
                    return;
                }
                self.go_to_markup(id, sheet);
            }
        }
    }

    fn toggle_checked(&mut self, id: u64) {
        let Some(before) = self.takeoff.markups.iter().find(|m| m.id == id).cloned() else { return };
        if let Some(m) = self.takeoff.markups.iter_mut().find(|m| m.id == id) {
            m.checked = !m.checked;
        }
        self.undo.push(Undo::MarkupModified(before));
        self.save_takeoff();
        self.invalidate();
    }

    /// Select a markup and bring it into view.
    pub(super) fn go_to_markup(&mut self, id: u64, sheet: u32) {
        self.go_to_page(sheet as i64);
        let Some(b) = self.takeoff.markups.iter().find(|m| m.id == id).map(|m| m.bounds()) else { return };
        self.set_sel_markup(Some(id));
        self.selected = None;
        let (cw, ch) = self.canvas();
        let (left, top) = (self.left_inset(), self.top_inset());
        let (cx, cy) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0);
        let z = self.view.zoom.min((cw - left) * 0.8 / (b[2] - b[0]).max(1.0)).min((ch - top) * 0.8 / (b[3] - b[1]).max(1.0));
        self.view = crate::view::View { zoom: z, ox: left + (cw - left) / 2.0 - cx * z, oy: top + (ch - top) / 2.0 - cy * z };
        self.fit = crate::view::FitMode::None;
        self.view_changed();
        self.update_jobs(true);
        self.invalidate();
    }

    pub(super) fn ask_reply(&mut self, id: u64) {
        self.prompt = Some(Prompt {
            title: "Reply".into(),
            hint: "Your reply is added to this markup's thread (and saved with the drawing).".into(),
            text: String::new(),
            purpose: PromptFor::Reply { id },
        });
        self.invalidate();
    }

    pub(super) fn add_reply(&mut self, id: u64, text: String) {
        let text = text.trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some(before) = self.takeoff.markups.iter().find(|m| m.id == id).cloned() else { return };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        if let Some(m) = self.takeoff.markups.iter_mut().find(|m| m.id == id) {
            m.replies.push(Reply { author: author(), text, created: now });
        }
        self.undo.push(Undo::MarkupModified(before));
        self.save_takeoff();
        self.invalidate();
    }

    // ------------------------------------------------------------- menus

    pub(super) fn markup_list_menu_items(&self, chip: Chip) -> Vec<MenuItem> {
        let f = &self.markup_filter;
        match chip {
            Chip::Scope => vec![item(CMD_F, "All sheets", !f.this_sheet), item(CMD_F + 1, "This sheet only", f.this_sheet)],
            Chip::Status => {
                let mut v = vec![item(CMD_F, "Any status", f.status.is_none())];
                v.extend(Status::ALL.iter().enumerate().map(|(i, st)| item(CMD_F + 1 + i, st.name(), f.status == Some(*st))));
                v.push(sep());
                v.push(item(CMD_F + 50, "Hide checked", f.hide_checked));
                v.push(item(CMD_F + 51, "Overdue only", f.overdue));
                v.push(item(CMD_F + 52, "May be addressed only (drawing changed)", f.may_address));
                v
            }
            Chip::Author => {
                let mut v = vec![item(CMD_F, "Anyone", f.author.is_none())];
                for (i, a) in self.markup_authors().iter().enumerate() {
                    v.push(item(CMD_F + 1 + i, if a.is_empty() { "(no author)" } else { a }, f.author.as_ref() == Some(a)));
                }
                v
            }
            Chip::Kind => {
                let mut v = vec![item(CMD_F, "Any type", f.kind.is_none())];
                for (i, k) in self.markup_kinds().iter().enumerate() {
                    v.push(item(CMD_F + 1 + i, k.name(), f.kind == Some(*k)));
                }
                v
            }
            Chip::Sort => vec![
                item(CMD_F, "By sheet", f.sort == SortBy::Sheet),
                item(CMD_F + 1, "Newest first", f.sort == SortBy::Newest),
                item(CMD_F + 2, "By status", f.sort == SortBy::Status),
                item(CMD_F + 3, "By author", f.sort == SortBy::Author),
            ],
            Chip::Report => vec![
                item(CMD_REPORT_XLSX, "Markups summary as Excel (.xlsx)\u{2026}", false),
                item(CMD_REPORT_CSV, "Markups summary as CSV\u{2026}", false),
                item(CMD_REPORT_PDF, "Markups summary as PDF\u{2026}", false),
            ],
        }
    }

    pub(super) fn markup_list_menu_result(&mut self, chip: Chip, cmd: usize) {
        let i = cmd.checked_sub(CMD_F);
        match chip {
            Chip::Scope => self.markup_filter.this_sheet = i == Some(1),
            Chip::Status => match i {
                Some(0) => self.markup_filter.status = None,
                Some(50) => self.markup_filter.hide_checked = !self.markup_filter.hide_checked,
                Some(51) => self.markup_filter.overdue = !self.markup_filter.overdue,
                Some(52) => self.markup_filter.may_address = !self.markup_filter.may_address,
                Some(k) if k >= 1 && k <= Status::ALL.len() => self.markup_filter.status = Some(Status::ALL[k - 1]),
                _ => {}
            },
            Chip::Author => {
                let authors = self.markup_authors();
                self.markup_filter.author = i.filter(|k| *k >= 1).and_then(|k| authors.get(k - 1).cloned());
            }
            Chip::Kind => {
                let kinds = self.markup_kinds();
                self.markup_filter.kind = i.filter(|k| *k >= 1).and_then(|k| kinds.get(k - 1).copied());
            }
            Chip::Sort => {
                self.markup_filter.sort = match i {
                    Some(1) => SortBy::Newest,
                    Some(2) => SortBy::Status,
                    Some(3) => SortBy::Author,
                    _ => SortBy::Sheet,
                }
            }
            Chip::Report => {
                self.pending_export = match cmd {
                    CMD_REPORT_XLSX => Some(ExportKind::MarkupsExcel),
                    CMD_REPORT_CSV => Some(ExportKind::MarkupsCsv),
                    CMD_REPORT_PDF => Some(ExportKind::MarkupsPdf),
                    _ => None,
                };
                if self.pending_export.is_some() && self.filtered_markups().is_empty() {
                    self.pending_export = None;
                    self.pending_info = Some("No markups to report (check the filters).".into());
                }
            }
        }
        let i = super::panel::markups_tab_index();
        self.panel_scroll[i] = 0.0;
        self.invalidate();
    }

    /// Reply from a markup's right-click menu.
    pub(super) fn reply_menu_item() -> MenuItem {
        item(CMD_REPLY, "Reply\u{2026}", false)
    }

    pub(super) fn is_reply_cmd(cmd: usize) -> bool {
        cmd == CMD_REPLY
    }

    fn markup_authors(&self) -> Vec<String> {
        let mut v: Vec<String> = self.takeoff.markups.iter().map(|m| m.author.clone()).collect();
        v.sort();
        v.dedup();
        v
    }

    fn markup_kinds(&self) -> Vec<MKind> {
        let mut v: Vec<MKind> = Vec::new();
        for m in &self.takeoff.markups {
            let k = norm(m.kind);
            if !v.contains(&k) {
                v.push(k);
            }
        }
        v
    }

    // ------------------------------------------------------------ report

    /// The report table (header first) for the markups in the list.
    fn markup_report_rows(&self) -> Vec<Vec<String>> {
        let mut rows = vec![["#", "Sheet", "Type", "Text", "Author", "Date", "Status", "Due", "Ref", "Checked", "Replies"].map(String::from).to_vec()];
        for (i, m) in self.filtered_markups().iter().enumerate() {
            let label = self.sheet_label(m.sheet);
            let sheet = if label.is_empty() { format!("{}", m.sheet + 1) } else { format!("{} {label}", m.sheet + 1) };
            let replies = m.replies.iter().map(|r| format!("{} ({}): {}", r.author, date(r.created), r.text.replace('\n', " "))).collect::<Vec<_>>().join(" | ");
            rows.push(vec![
                format!("{}", i + 1),
                sheet,
                m.kind.name().into(),
                m.text.replace('\n', " "),
                m.author.clone(),
                if m.created > 0 { date(m.created) } else { String::new() },
                if m.status == Status::None { String::new() } else { m.status.name().into() },
                m.due.clone().unwrap_or_default(),
                m.refno.clone().unwrap_or_default(),
                if m.checked { "yes".into() } else { String::new() },
                replies,
            ]);
        }
        rows
    }

    pub fn export_markup_report(&mut self, kind: ExportKind, path: PathBuf) {
        let rows = self.markup_report_rows();
        let n = rows.len() - 1;
        let name = self.doc.as_ref().map(|d| d.name.clone()).unwrap_or_default();
        let result: Result<(), String> = match kind {
            ExportKind::MarkupsCsv => {
                let q = |c: &str| if c.contains([',', '"', '\n']) { format!("\"{}\"", c.replace('"', "\"\"")) } else { c.to_string() };
                let text: String = rows.iter().map(|r| r.iter().map(|c| q(c)).collect::<Vec<_>>().join(",") + "\n").collect();
                std::fs::write(&path, text).map_err(|e| e.to_string())
            }
            ExportKind::MarkupsExcel => (|| -> Result<(), rust_xlsxwriter::XlsxError> {
                let mut wb = rust_xlsxwriter::Workbook::new();
                let ws = wb.add_worksheet();
                ws.set_name("Markups")?;
                let head = rust_xlsxwriter::Format::new()
                    .set_bold()
                    .set_font_color(rust_xlsxwriter::Color::White)
                    .set_background_color(rust_xlsxwriter::Color::RGB(0xC62828));
                for (r, row) in rows.iter().enumerate() {
                    for (c, v) in row.iter().enumerate() {
                        if r == 0 {
                            ws.write_string_with_format(0, c as u16, v, &head)?;
                        } else if c == 0 {
                            ws.write_number(r as u32, 0, (r) as f64)?;
                        } else {
                            ws.write_string(r as u32, c as u16, v)?;
                        }
                    }
                }
                ws.autofilter(0, 0, n as u32, 10)?;
                for (c, w) in [(0u16, 5.0), (1, 22.0), (2, 12.0), (3, 50.0), (4, 14.0), (5, 12.0), (6, 12.0), (7, 12.0), (8, 12.0), (9, 9.0), (10, 60.0)] {
                    ws.set_column_width(c, w)?;
                }
                ws.set_freeze_panes(1, 0)?;
                wb.save(&path)
            })()
            .map_err(|e| e.to_string()),
            ExportKind::MarkupsPdf => {
                let widths = [22.0, 96.0, 54.0, 164.0, 60.0, 52.0, 52.0, 52.0, 50.0, 30.0, 88.0];
                crate::pdfium::table_pdf(&format!("Markups \u{2014} {name}"), &format!("{n} markups (as filtered in the Markups list)"), &rows, &widths)
                    .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()))
            }
            _ => Ok(()),
        };
        match result {
            Ok(()) => self.pending_info = Some(format!("Saved a summary of {n} markups to\n{}", path.display())),
            Err(e) => self.pending_error = Some(format!("Could not write {}:\n{e}", path.display())),
        }
    }
}
