//! The Sheet Log screen: sheets down the side (grouped by discipline),
//! issues across the top (oldest first), one cell per sheet and issue
//! saying what that issue did to the sheet. Ctrl+L or the Project tab
//! opens it. Clicking a cell opens that version of the sheet beside the
//! log, over the version before it; the arrow keys then move through the
//! log (up / down: sheets, left / right: issues) and the drawing follows.
//! The divider between log and drawing can be dragged. The mouse wheel
//! scrolls the rows, Shift+wheel the issues.

use std::cell::RefCell;

use super::report::ReportJump;
use super::{App, Restore, ACCENT, BTN_BG, TEXT, TEXT_DIM};
use crate::sheetlog::{build, Cell, SheetLog};
use crate::sheets::normalize;
use crate::view::RectF;
use crate::worker::Change;

const BAR_H: f32 = 44.0;
const HEAD_H: f32 = 58.0;
const ROW_H: f32 = 24.0;
const GROUP_H: f32 = 22.0;
const SHEET_W: f32 = 300.0;
/// The sheet column when the log sits beside the drawing.
const SHEET_W_SPLIT: f32 = 214.0;
const COL_W: f32 = 104.0;

#[derive(Default)]
pub struct LogView {
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub changed_only: bool,
    /// The selected cell (row, issue column).
    pub sel: Option<(usize, usize)>,
    /// The drawing shows beside the log (after a cell was opened).
    pub split: bool,
    /// Dragging the divider: (mouse x, log width) at the start.
    drag: Option<(f32, f32)>,
    /// A cell to show once the file being opened has finished opening
    /// (arrows pressed faster than files open): (row, col, keep view).
    pending: Option<(usize, usize, bool)>,
    /// The log, rebuilt when the project changes: (project generation, log).
    cache: RefCell<Option<(u64, SheetLog)>>,
}

/// A line of the grid: a discipline heading or a sheet row (index).
#[derive(Clone, Copy, PartialEq)]
enum Line {
    Group(Option<char>),
    Sheet(usize),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Close,
    ChangedOnly,
    Export,
    /// Show / hide the drawing beside the log.
    Split,
    /// The divider between log and drawing.
    Divider,
    Cell(usize, usize),
    Inside,
}

impl App {
    pub(super) fn toggle_sheet_log(&mut self) {
        if self.sheet_log.take().is_some() {
            self.invalidate();
            return;
        }
        if self.project.as_ref().is_none_or(|p| p.data.issues.is_empty()) {
            self.pending_info = Some("The Sheet Log needs a project with issues: open or create one in the Project tab (Ctrl+B), then add its sets, deltas and addenda.".into());
            return;
        }
        self.sheet_log = Some(LogView::default());
        self.invalidate();
    }

    /// The log, rebuilt only when the project has changed.
    fn log_data(&self) -> Option<std::cell::Ref<'_, SheetLog>> {
        let (v, p) = (self.sheet_log.as_ref()?, self.project.as_ref()?);
        let gen = p.gen.get();
        let stale = v.cache.borrow().as_ref().is_none_or(|(g, _)| *g != gen);
        if stale {
            *v.cache.borrow_mut() = Some((gen, build(&p.data)));
        }
        Some(std::cell::Ref::map(v.cache.borrow(), |c| &c.as_ref().unwrap().1))
    }

    fn log_rect(&self) -> Option<RectF> {
        let v = self.sheet_log.as_ref()?;
        let (cw, ch) = self.canvas();
        let l = self.panel_w();
        Some(if v.split { RectF::new(l, 0.0, l + self.log_split_w(), ch) } else { RectF::new(l, self.tabbar_h(), cw, ch) })
    }

    /// Width the log takes beside the drawing (0 unless split).
    pub(super) fn log_split_w(&self) -> f32 {
        if !self.sheet_log.as_ref().is_some_and(|v| v.split) {
            return 0.0;
        }
        let s = self.s();
        let room = self.canvas().0 - self.panel_w();
        (self.settings.log_w * s).clamp(360.0 * s, (room - 360.0 * s).max(360.0 * s)).round()
    }

    fn sheet_w(&self) -> f32 {
        if self.sheet_log.as_ref().is_some_and(|v| v.split) { SHEET_W_SPLIT } else { SHEET_W }
    }

    pub(super) fn over_sheet_log(&self, x: f32, y: f32) -> bool {
        self.log_rect().is_some_and(|r| r.contains_pt(x, y))
    }

    fn log_lines(&self, log: &SheetLog) -> Vec<Line> {
        let changed_only = self.sheet_log.as_ref().is_some_and(|v| v.changed_only);
        let mut out = Vec::new();
        let mut last = None;
        for (i, r) in log.rows.iter().enumerate() {
            if changed_only && !r.cells.iter().skip(1).any(|c| c.revised() || matches!(c, Cell::Removed)) {
                continue;
            }
            if last != Some(r.discipline) {
                out.push(Line::Group(r.discipline));
                last = Some(r.discipline);
            }
            out.push(Line::Sheet(i));
        }
        out
    }

    fn log_buttons(&self, r: &RectF) -> [(Hit, RectF); 4] {
        let s = self.s();
        let y0 = r.t + 8.0 * s;
        let x = RectF::new(r.r - 40.0 * s, y0, r.r - 12.0 * s, y0 + 28.0 * s);
        let sp = RectF::new(x.l - 70.0 * s, y0, x.l - 6.0 * s, y0 + 28.0 * s);
        let ex = RectF::new(sp.l - 76.0 * s, y0, sp.l - 6.0 * s, y0 + 28.0 * s);
        let co = RectF::new(ex.l - 96.0 * s, y0, ex.l - 6.0 * s, y0 + 28.0 * s);
        [(Hit::ChangedOnly, co), (Hit::Export, ex), (Hit::Split, sp), (Hit::Close, x)]
    }

    fn log_hit(&self, x: f32, y: f32) -> Option<Hit> {
        let r = self.log_rect()?;
        if !r.contains_pt(x, y) {
            return None;
        }
        if let Some((h, _)) = self.log_buttons(&r).into_iter().find(|(_, b)| b.contains_pt(x, y)) {
            return Some(h);
        }
        let s = self.s();
        let v = self.sheet_log.as_ref()?;
        if v.split && x >= r.r - 6.0 * s {
            return Some(Hit::Divider);
        }
        let body_t = r.t + (BAR_H + HEAD_H) * s;
        let cols_l = r.l + self.sheet_w() * s;
        if y < body_t || x < cols_l {
            return Some(Hit::Inside);
        }
        let log = self.log_data()?;
        let lines = self.log_lines(&log);
        let mut ly = body_t - v.scroll_y;
        for line in lines {
            let h = match line {
                Line::Group(_) => GROUP_H,
                Line::Sheet(_) => ROW_H,
            } * s;
            if y >= ly && y < ly + h {
                if let Line::Sheet(i) = line {
                    let col = ((x - cols_l + v.scroll_x) / (COL_W * s)).floor() as isize;
                    if col >= 0 && (col as usize) < log.issues.len() {
                        return Some(Hit::Cell(i, col as usize));
                    }
                }
                break;
            }
            ly += h;
        }
        Some(Hit::Inside)
    }

    // ------------------------------------------------------------- input

    /// Mouse down. Returns true if it was on the log.
    pub(super) fn sheet_log_click(&mut self, x: f32, y: f32) -> bool {
        let Some(hit) = self.log_hit(x, y) else { return false };
        match hit {
            Hit::Close => {
                let was_split = self.sheet_log.as_ref().is_some_and(|v| v.split);
                self.sheet_log = None;
                if was_split {
                    self.apply_fit(super::FitMode::Page);
                }
            }
            Hit::Split => {
                let sel = self.sheet_log.as_ref().and_then(|v| v.sel);
                let split = self.sheet_log.as_ref().is_some_and(|v| v.split);
                if split {
                    self.set_log_split(false);
                } else if let Some((r, c)) = sel {
                    self.select_log_cell(r, c, false);
                } else {
                    self.status = Some("Click a cell to show that sheet beside the log.".into());
                }
            }
            Hit::Divider => {
                let w = self.settings.log_w;
                if let Some(v) = self.sheet_log.as_mut() {
                    v.drag = Some((x, w));
                }
            }
            Hit::ChangedOnly => {
                if let Some(v) = self.sheet_log.as_mut() {
                    v.changed_only = !v.changed_only;
                    v.scroll_y = 0.0;
                }
            }
            Hit::Export => self.pending_export = Some(super::tools::ExportKind::SheetLog),
            Hit::Cell(row, col) => self.select_log_cell(row, col, false),
            Hit::Inside => {}
        }
        self.invalidate();
        true
    }

    /// Wheel over the log: rows (or issues with Shift). True if handled.
    pub(super) fn sheet_log_wheel(&mut self, x: f32, y: f32, delta: f32, sideways: bool) -> bool {
        let Some(r) = self.log_rect().filter(|r| r.contains_pt(x, y)) else { return false };
        let s = self.s();
        let (rows_h, cols_w) = match self.log_data() {
            Some(log) => {
                let lines = self.log_lines(&log);
                let h: f32 = lines.iter().map(|l| if matches!(l, Line::Group(_)) { GROUP_H } else { ROW_H }).sum::<f32>() * s;
                (h, (log.issues.len() as f32 + 1.0) * COL_W * s)
            }
            None => (0.0, 0.0),
        };
        let view_h = r.h() - (BAR_H + HEAD_H) * s;
        let view_w = r.w() - self.sheet_w() * s;
        if let Some(v) = self.sheet_log.as_mut() {
            if sideways {
                v.scroll_x = (v.scroll_x - delta * COL_W * s).clamp(0.0, (cols_w - view_w).max(0.0));
            } else {
                v.scroll_y = (v.scroll_y - delta * 3.0 * ROW_H * s).clamp(0.0, (rows_h - view_h + 20.0 * s).max(0.0));
            }
        }
        self.invalidate();
        true
    }

    /// Show or hide the drawing beside the log; the drawing refits.
    fn set_log_split(&mut self, on: bool) {
        let Some(v) = self.sheet_log.as_mut() else { return };
        if v.split == on {
            return;
        }
        v.split = on;
        v.scroll_x = 0.0;
        self.apply_fit(super::FitMode::Page);
        self.invalidate();
    }

    /// Select cell (`row`, `col`) and show that version of the sheet beside
    /// the log, over its previous version. `keep_view`: same sheet, another
    /// issue (left / right): keep the zoom and position.
    pub(super) fn select_log_cell(&mut self, row: usize, col: usize, keep_view: bool) {
        self.sheet_click_elsewhere();
        if let Some(v) = self.sheet_log.as_mut() {
            v.sel = Some((row, col));
        }
        self.set_log_split(true);
        self.ensure_log_sel_visible();
        // A file is still opening: show this cell when it's done (the
        // newest request wins, so fast arrowing doesn't queue up).
        if self.busy_opening() {
            if let Some(v) = self.sheet_log.as_mut() {
                v.pending = Some((row, col, keep_view));
            }
            // An earlier arrow press's jump is out of date now.
            self.report_jump = None;
            self.invalidate();
            return;
        }
        if let Some(v) = self.sheet_log.as_mut() {
            v.pending = None;
        }
        let Some(p) = &self.project else { return };
        let Some(log) = self.log_data() else { return };
        let (Some(r), Some(&issue)) = (log.rows.get(row), log.issues.get(col)) else { return };
        let number = r.number.clone();
        // Not in this issue: the version in force then (the newest before it).
        let shown_col = (0..=col).rev().find(|&k| !matches!(r.cells[k], Cell::Absent | Cell::Removed));
        // Removed here, or absent here after being removed earlier.
        let removed = match r.cells[col] {
            Cell::Removed => true,
            Cell::Absent => (0..col).rev().find(|&k| !matches!(r.cells[k], Cell::Absent)).is_some_and(|k| matches!(r.cells[k], Cell::Removed)),
            _ => false,
        };
        let issue_ids = log.issues.clone();
        drop(log);
        let in_this = shown_col == Some(col);
        let Some(shown) = shown_col.filter(|_| !removed) else {
            self.status = Some(if removed { format!("{number} was removed by then") } else { format!("{number} wasn't issued yet") });
            self.invalidate();
            return;
        };
        let shown_issue = issue_ids[shown];
        let key = normalize(&number);
        let folder = p.folder();
        let Some(iss) = p.data.issue(shown_issue) else { return };
        let Some(sheet) = iss.used().find(|s| s.number.as_deref().map(normalize) == Some(key.clone())).cloned() else { return };
        let versions = p.data.history(&number);
        let prev = versions.iter().position(|(i, _)| i.id == shown_issue).and_then(|k| k.checked_sub(1)).map(|k| versions[k].1.clone());
        let path = folder.join(&sheet.file);
        let (name, report) = (iss.name.clone(), iss.report.clone());
        let this_name = p.data.issue(issue).map(|i| i.name.clone()).unwrap_or_default();
        if !path.exists() {
            self.pending_error = Some(format!("This sheet's PDF isn't there any more:\n{}", path.display()));
            return;
        }
        // Same sheet, other issue: keep the view. Another sheet: whole sheet.
        let fit = if keep_view { self.fit } else { super::FitMode::Page };
        let open_here = |a: &mut App| {
            if !a.doc.as_ref().is_some_and(|d| crate::settings::same_path(&d.path, &path)) {
                a.restore = Some(Restore { path: path.clone(), page: sheet.page, view: a.view, fit });
            }
        };
        match (in_this, prev) {
            // The version issued here, over the one before it.
            (true, Some(prev)) => {
                let found = report.as_ref().and_then(|rep| {
                    let d = rep.sheets.iter().find(|d| d.new == sheet && d.old == prev)?;
                    let uses = rep.uses_clouds();
                    let changes: Vec<Change> = d
                        .changes
                        .iter()
                        .map(|c| Change {
                            rect: RectF::new(c.rect[0], c.rect[1], c.rect[2], c.rect[3]),
                            added: c.added,
                            removed: c.removed,
                            clouded: if c.title_block || !uses { None } else { c.clouded },
                        })
                        .collect();
                    Some((d.shift, changes, d.empty_clouds.iter().map(|r| RectF::new(r[0], r[1], r[2], r[3])).collect::<Vec<_>>()))
                });
                let (shift, changes, empty) = match found {
                    Some((s, c, e)) => (s, Some(c), e),
                    None => ((0.0, 0.0), None, Vec::new()),
                };
                open_here(self);
                self.report_jump = Some(ReportJump { new_path: path, new_page: sheet.page, old_path: folder.join(&prev.file), old_page: prev.page, shift, changes, empty, ix: None });
                self.try_report_jump();
                self.status = Some(format!("{number} in {name}, over the version before it  \u{00B7}  \u{2191}\u{2193} sheets  \u{2190}\u{2192} issues"));
            }
            // First version, or not in this issue: the sheet on its own.
            (_, _) => {
                self.report_jump = None;
                if self.doc.as_ref().is_some_and(|d| crate::settings::same_path(&d.path, &path)) {
                    self.go_to_page(sheet.page as i64);
                } else {
                    open_here(self);
                    self.open(path);
                }
                // After the switch: a tab brought back may carry an old compare.
                if self.cmp.is_some() {
                    self.end_compare();
                }
                self.status = Some(if in_this {
                    format!("{number} as first issued in {name}")
                } else {
                    format!("{number} isn't in {this_name}: showing the version in force then, from {name}")
                });
            }
        }
        self.invalidate();
    }

    /// After a file opened: show the cell asked for meanwhile, if any.
    pub(super) fn retry_log_open(&mut self) {
        if self.busy_opening() {
            return;
        }
        if let Some((r, c, k)) = self.sheet_log.as_mut().and_then(|v| v.pending.take()) {
            self.select_log_cell(r, c, k);
        }
    }

    /// Arrow keys while the log is open: move the selected cell (and the
    /// drawing beside it). True if used.
    pub(super) fn sheet_log_nav(&mut self, dr: i64, dc: i64) -> bool {
        let Some(v) = &self.sheet_log else { return false };
        let Some(log) = self.log_data() else { return false };
        let rows: Vec<usize> = self.log_lines(&log).into_iter().filter_map(|l| if let Line::Sheet(i) = l { Some(i) } else { None }).collect();
        let ncols = log.issues.len();
        drop(log);
        if rows.is_empty() || ncols == 0 {
            return false;
        }
        let (row, col) = v.sel.unwrap_or((rows[0], ncols - 1));
        let pos = rows.iter().position(|r| *r == row).unwrap_or(0) as i64;
        let new_row = rows[(pos + dr).clamp(0, rows.len() as i64 - 1) as usize];
        let new_col = (col as i64 + dc).clamp(0, ncols as i64 - 1) as usize;
        if v.sel == Some((new_row, new_col)) {
            return true;
        }
        self.select_log_cell(new_row, new_col, dr == 0);
        true
    }

    /// Scroll the log so the selected cell is visible.
    fn ensure_log_sel_visible(&mut self) {
        let (Some(r), Some(v)) = (self.log_rect(), self.sheet_log.as_ref()) else { return };
        let Some((row, col)) = v.sel else { return };
        let s = self.s();
        let Some(log) = self.log_data() else { return };
        let lines = self.log_lines(&log);
        drop(log);
        let mut y = 0.0;
        for l in &lines {
            if *l == Line::Sheet(row) {
                break;
            }
            y += if matches!(l, Line::Group(_)) { GROUP_H } else { ROW_H } * s;
        }
        let view_h = r.h() - (BAR_H + HEAD_H) * s;
        let x = col as f32 * COL_W * s;
        let view_w = r.w() - self.sheet_w() * s;
        if let Some(v) = self.sheet_log.as_mut() {
            if y < v.scroll_y {
                v.scroll_y = y;
            } else if y + ROW_H * s > v.scroll_y + view_h {
                v.scroll_y = y + ROW_H * s - view_h;
            }
            if x < v.scroll_x {
                v.scroll_x = x;
            } else if x + COL_W * s > v.scroll_x + view_w {
                v.scroll_x = x + COL_W * s - view_w;
            }
        }
    }

    /// Dragging the divider (mouse move). True if dragging.
    pub(super) fn log_divider_drag(&mut self, x: f32) -> bool {
        let Some((x0, w0)) = self.sheet_log.as_ref().and_then(|v| v.drag) else { return false };
        self.settings.log_w = (w0 + (x - x0) / self.s()).clamp(360.0, 4000.0);
        self.invalidate();
        true
    }

    /// End of a divider drag (mouse up): the drawing refits. True if it was one.
    pub(super) fn log_divider_end(&mut self) -> bool {
        let Some(v) = self.sheet_log.as_mut() else { return false };
        if v.drag.take().is_none() {
            return false;
        }
        self.settings.save();
        self.apply_fit(super::FitMode::Page);
        self.invalidate();
        true
    }

    /// Esc: hide the drawing beside the log, or else close the log.
    pub(super) fn sheet_log_escape(&mut self) {
        if self.sheet_log.as_ref().is_some_and(|v| v.split) {
            self.set_log_split(false);
        } else {
            self.sheet_log = None;
            self.invalidate();
        }
    }

    /// Ctrl+L: show or hide the log (the drawing takes the room back).
    pub(super) fn sheet_log_key(&mut self) {
        let was_split = self.sheet_log.as_ref().is_some_and(|v| v.split);
        self.toggle_sheet_log();
        if was_split {
            self.apply_fit(super::FitMode::Page);
        }
    }

    pub(super) fn export_sheet_log(&mut self, path: std::path::PathBuf) {
        let Some(p) = &self.project else { return };
        let log = build(&p.data);
        let title = format!("{} \u{2014} sheet log", p.data.name);
        match crate::sheetlog::write_xlsx(&path, &title, &p.data, &log) {
            Ok(()) => self.pending_info = Some(format!("Saved the sheet log ({} sheets, {} issues) to\n{}", log.rows.len(), log.issues.len(), path.display())),
            Err(e) => self.pending_error = Some(format!("Could not write {}:\n{e}", path.display())),
        }
    }

    // ---------------------------------------------------------- painting

    pub(super) fn paint_sheet_log(&self) {
        let (Some(r), Some(v), Some(p)) = (self.log_rect(), self.sheet_log.as_ref(), self.project.as_ref()) else { return };
        let Some(log) = self.log_data() else { return };
        let s = self.s();
        let (mx, my) = (self.mouse.0 as f32, self.mouse.1 as f32);
        let hit = self.log_hit(mx, my);
        let ctx = &self.gfx.ctx;
        self.fill(&r, 0x16191d, 1.0);
        // Top bar.
        let lines = self.log_lines(&log);
        let shown = lines.iter().filter(|l| matches!(l, Line::Sheet(_))).count();
        let bar_r = self.log_buttons(&r)[0].1.l - 8.0 * s;
        self.text(&format!("Sheet Log  \u{00B7}  {}", p.data.name), &self.fonts.ui, &RectF::new(r.l + 14.0 * s, r.t + 8.0 * s, bar_r, r.t + 24.0 * s), TEXT);
        let help = if v.split { format!("{shown} sheets \u{00B7} {} issues  \u{00B7}  \u{2191}\u{2193} sheets  \u{2190}\u{2192} issues", log.issues.len()) } else { format!("{shown} sheets \u{00B7} {} issues   \u{00B7}   click a cell to show that version beside the log   \u{00B7}   wheel: sheets, Shift+wheel: issues", log.issues.len()) };
        self.text(&help, &self.fonts.small, &RectF::new(r.l + 14.0 * s, r.t + 25.0 * s, bar_r, r.t + 41.0 * s), TEXT_DIM);
        for (h, b) in self.log_buttons(&r) {
            let on = (h == Hit::ChangedOnly && v.changed_only) || (h == Hit::Split && v.split);
            self.fill(&b, if hit == Some(h) || on { ACCENT } else { BTN_BG }, 1.0);
            let label = match h {
                Hit::ChangedOnly => "Changed",
                Hit::Export => "Excel\u{2026}",
                Hit::Split => "Sheet \u{25E8}",
                _ => "\u{00D7}",
            };
            self.text(label, &self.fonts.ui_center, &b, TEXT);
        }
        let head_t = r.t + BAR_H * s;
        let body_t = head_t + HEAD_H * s;
        let cols_l = r.l + self.sheet_w() * s;
        // Hovered cell's row and column, for the crosshair highlight.
        let (hr, hc) = match hit {
            Some(Hit::Cell(a, b)) => (Some(a), Some(b)),
            _ => (None, None),
        };
        // Body (clipped below the header).
        let body = RectF::new(r.l, body_t, r.r, r.b);
        unsafe {
            ctx.PushAxisAlignedClip(&super::d2r(&body), windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
        }
        let mut y = body_t - v.scroll_y;
        for line in &lines {
            let h = if matches!(line, Line::Group(_)) { GROUP_H } else { ROW_H } * s;
            if y > r.b {
                break;
            }
            if y + h >= body_t {
                match line {
                    Line::Group(d) => {
                        self.fill(&RectF::new(r.l, y, r.r, y + h), 0x23272c, 1.0);
                        let name = d.map(|c| format!("{c}  \u{2014}  {}", crate::sheets::discipline_name(c))).unwrap_or_else(|| "Other".into());
                        self.text(&name, &self.fonts.small, &RectF::new(r.l + 10.0 * s, y + 3.0 * s, r.r, y + h), ACCENT);
                    }
                    Line::Sheet(i) => {
                        let row = &log.rows[*i];
                        if hr == Some(*i) {
                            self.fill(&RectF::new(r.l, y, r.r, y + h), 0x2a2f35, 1.0);
                        }
                        let selected_row = v.sel.is_some_and(|(sr, _)| sr == *i);
                        if selected_row {
                            self.fill(&RectF::new(r.l, y, cols_l, y + h), 0x3d2a2a, 1.0);
                            self.fill(&RectF::new(r.l, y, r.l + 3.0 * s, y + h), ACCENT, 1.0);
                        }
                        self.text(&row.number, &self.fonts.small, &RectF::new(r.l + 12.0 * s, y + 4.0 * s, r.l + 78.0 * s, y + h), TEXT);
                        self.text(&row.title, &self.fonts.small, &RectF::new(r.l + 80.0 * s, y + 4.0 * s, cols_l - 6.0 * s, y + h), TEXT_DIM);
                        unsafe {
                            ctx.PushAxisAlignedClip(&super::d2r(&RectF::new(cols_l, body_t, r.r, r.b)), windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
                        }
                        for (k, c) in row.cells.iter().enumerate() {
                            let x0 = cols_l + k as f32 * COL_W * s - v.scroll_x;
                            if x0 > r.r || x0 + COL_W * s < cols_l {
                                continue;
                            }
                            let cr = RectF::new(x0 + 2.0 * s, y + 2.0 * s, x0 + COL_W * s - 2.0 * s, y + h - 2.0 * s);
                            self.paint_log_cell(c, &cr, hr == Some(*i) && hc == Some(k));
                            if v.sel == Some((*i, k)) {
                                unsafe {
                                    self.brush.SetColor(&super::rgb(0xffffff, 1.0));
                                    ctx.DrawRectangle(&super::d2r(&RectF::new(cr.l - 1.0 * s, cr.t - 1.0 * s, cr.r + 1.0 * s, cr.b + 1.0 * s)), &self.brush, 2.5 * s, None);
                                }
                            }
                        }
                        // Latest.
                        let x0 = cols_l + row.cells.len() as f32 * COL_W * s - v.scroll_x;
                        if let Some(iss) = row.latest().and_then(|k| p.data.issue(log.issues[k])) {
                            self.text(&iss.short_kind(), &self.fonts.small, &RectF::new(x0 + 8.0 * s, y + 4.0 * s, x0 + COL_W * s, y + h), TEXT);
                        }
                        unsafe {
                            ctx.PopAxisAlignedClip();
                        }
                    }
                }
            }
            y += h;
        }
        unsafe {
            ctx.PopAxisAlignedClip();
        }
        // Header row (issues), scrolled sideways with the cells.
        self.fill(&RectF::new(r.l, head_t, r.r, body_t), 0x1d2126, 1.0);
        self.text("Sheet", &self.fonts.small, &RectF::new(r.l + 12.0 * s, body_t - 20.0 * s, r.l + 92.0 * s, body_t - 4.0 * s), TEXT_DIM);
        self.text("Title", &self.fonts.small, &RectF::new(r.l + 94.0 * s, body_t - 20.0 * s, cols_l, body_t - 4.0 * s), TEXT_DIM);
        unsafe {
            ctx.PushAxisAlignedClip(&super::d2r(&RectF::new(cols_l, head_t, r.r, body_t)), windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
        }
        for (k, id) in log.issues.iter().enumerate() {
            let Some(iss) = p.data.issue(*id) else { continue };
            let x0 = cols_l + k as f32 * COL_W * s - v.scroll_x;
            if hc == Some(k) {
                self.fill(&RectF::new(x0, head_t, x0 + COL_W * s, body_t), 0x2a2f35, 1.0);
            }
            let set = !iss.partial();
            self.text(&iss.short_kind(), &self.fonts.ui, &RectF::new(x0 + 6.0 * s, head_t + 4.0 * s, x0 + COL_W * s - 4.0 * s, head_t + 22.0 * s), if set { ACCENT } else { TEXT });
            self.text(&iss.name, &self.fonts.small, &RectF::new(x0 + 6.0 * s, head_t + 22.0 * s, x0 + COL_W * s - 4.0 * s, head_t + 38.0 * s), TEXT);
            self.text(&iss.date, &self.fonts.small, &RectF::new(x0 + 6.0 * s, head_t + 38.0 * s, x0 + COL_W * s - 4.0 * s, head_t + 54.0 * s), TEXT_DIM);
            self.fill(&RectF::new(x0, head_t, x0 + 1.0, r.b), 0x2c3137, 1.0);
        }
        let x0 = cols_l + log.issues.len() as f32 * COL_W * s - v.scroll_x;
        self.text("Latest", &self.fonts.ui, &RectF::new(x0 + 8.0 * s, head_t + 4.0 * s, x0 + COL_W * s, head_t + 22.0 * s), TEXT_DIM);
        unsafe {
            ctx.PopAxisAlignedClip();
        }
        self.fill(&RectF::new(r.l, body_t - 1.0, r.r, body_t), 0x3a3f45, 1.0);
        self.fill(&RectF::new(cols_l - 1.0, head_t, cols_l, r.b), 0x3a3f45, 1.0);
        if log.rows.is_empty() {
            self.text("No numbered sheets yet: add issues in the Project tab and let their sheets be read.", &self.fonts.ui, &RectF::new(r.l + 14.0 * s, body_t + 14.0 * s, r.r, body_t + 40.0 * s), TEXT_DIM);
        }
        if v.split {
            let d = RectF::new(r.r - 4.0 * s, r.t, r.r, r.b);
            self.fill(&d, if hit == Some(Hit::Divider) || v.drag.is_some() { ACCENT } else { 0x3a3f45 }, 1.0);
        }
    }

    fn paint_log_cell(&self, c: &Cell, r: &RectF, hover: bool) {
        let s = self.s();
        let (fill, text, color): (Option<u32>, String, u32) = match c {
            Cell::Absent => (None, "\u{00B7}".into(), 0x4a4f55),
            Cell::Issued | Cell::Pending => (None, "\u{25CF} issued".into(), TEXT_DIM),
            Cell::New => (Some(0x1f4a2a), "\u{271A} new".into(), 0x9be7a8),
            Cell::Removed => (None, "\u{2716} removed".into(), 0xe06666),
            Cell::Same { renamed } => (None, if *renamed { "~ renamed".into() } else { "\u{2550} same".into() }, TEXT_DIM),
            Cell::Changed { changes, deltas, unclouded, .. } => {
                let mut t = format!("\u{25B2} {changes}");
                if !deltas.is_empty() {
                    t.push_str(&format!("  \u{0394}{}", deltas.join(",")));
                }
                if *unclouded > 0 {
                    t.push_str(&format!("  \u{26A0}{unclouded}"));
                }
                (Some(if *unclouded > 0 { 0x5a4512 } else { 0x4a3020 }), t, if *unclouded > 0 { 0xf9d06a } else { 0xf0a050 })
            }
        };
        if let Some(f) = fill {
            self.fill(r, f, 1.0);
        }
        if hover {
            unsafe {
                self.brush.SetColor(&super::rgb(ACCENT, 1.0));
                self.gfx.ctx.DrawRectangle(&super::d2r(r), &self.brush, 1.5 * s, None);
            }
        }
        self.text(&text, &self.fonts.small, &RectF::new(r.l + 6.0 * s, r.t + 2.0 * s, r.r - 2.0 * s, r.b), color);
    }
}
