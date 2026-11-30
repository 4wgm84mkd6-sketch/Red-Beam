//! The Project tab (Stage 3): a project is a list of issues (DD set,
//! 100% CD, Bulletin 4...), each with its date, phase and PDFs. Red-Beam
//! reads every sheet's number and title, lines sheets up across issues
//! by number, and shows each issue's sheet register: what was added,
//! removed or renamed since the issue before. The project file sits in
//! the project's folder; the drawings themselves are never changed.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender};

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use super::tools::{item, sep, MenuItem, MenuKind, Prompt, PromptFor};
use super::{App, ACCENT, BTN_BG, TEXT, TEXT_DIM, WM_APP_BG};
use crate::project::{guess_phase, parse_date, today, Change, IssueKind, Phase, Project, SheetRef};
use crate::settings::same_path;
use crate::view::RectF;

const CMD_ADD_FILES: usize = 100;
const CMD_ADD_FOLDER: usize = 101;
const CMD_PHASE: usize = 200;
const CMD_KIND: usize = 250;
const CMD_SHEET_OPEN: usize = 260;
const CMD_SHEET_ASSIGN: usize = 261;
const CMD_SHEET_DETECTED: usize = 262;
const CMD_SHEET_SKIP: usize = 263;

/// Sheets read from one issue's PDFs: (project file, issue, result).
pub type ReadResult = (PathBuf, u64, Result<Vec<SheetRef>, String>);

pub struct ProjectChannel {
    pub tx: Sender<ReadResult>,
    pub rx: Receiver<ReadResult>,
}

impl ProjectChannel {
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        ProjectChannel { tx, rx }
    }
}

/// The open project.
pub struct OpenProject {
    pub path: PathBuf,
    pub data: Project,
    /// Issue whose register is shown.
    pub expanded: Option<u64>,
    /// Also list the sheets that didn't change.
    pub show_same: bool,
    /// Issues whose sheets are being read.
    pub reading: Vec<u64>,
    /// Issue whose page-by-page sheet list is shown.
    pub sheet_list: Option<u64>,
    /// Subfolders of the project folder not added as issues yet.
    pub found: Vec<FoundFolder>,
    /// Issue reports being made.
    pub running: std::collections::HashMap<u64, super::report::Running>,
    /// Report thumbnails per (issue, sheet key).
    pub thumbs: std::collections::HashMap<(u64, String), super::report::Thumb>,
    /// Issue each issue's cost of change is measured from (default: the
    /// one before).
    pub cost_base: std::collections::HashMap<u64, u64>,
    /// Cost of change, computed when shown.
    pub costs: super::costs::CostCache,
    /// Bumped on every save, so views built from the project (the Sheet
    /// Log) know to rebuild.
    pub gen: std::cell::Cell<u64>,
    /// Comment counts on the current set, computed when shown.
    pub stats: super::comments::StatsCache,
    /// Last project search: (query, results).
    pub search: Option<(String, Vec<super::comments::Hit>)>,
}

impl OpenProject {
    pub fn folder(&self) -> PathBuf {
        self.path.parent().map(Path::to_path_buf).unwrap_or_default()
    }
}

/// An issue being added: files first, then name, phase and date.
#[derive(Clone, Debug, Default)]
pub struct IssueDraft {
    /// The project subfolder it came from, if any.
    pub folder: Option<PathBuf>,
    pub files: Vec<PathBuf>,
    pub name: String,
    pub phase: Phase,
    pub kind: IssueKind,
}

/// A subfolder of the project folder that holds an issue not added yet.
#[derive(Clone, Debug)]
pub struct FoundFolder {
    /// Relative to the project folder.
    pub rel: PathBuf,
    pub name: String,
    pub parsed: crate::project::FolderIssue,
    pub files: Vec<PathBuf>,
}

/// Every PDF in a folder and its subfolders, in natural order.
fn pdfs_under(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut items: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    items.sort_by_key(|p| crate::sheets::natural_key(&p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
    for p in items {
        if p.is_dir() {
            if depth < 4 {
                pdfs_under(&p, out, depth + 1);
            }
        } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) {
            out.push(p);
        }
    }
}

/// Something clickable in the Project tab.
#[derive(Clone, Debug, PartialEq)]
pub enum PRow {
    NewProject,
    OpenProject,
    Reopen(PathBuf),
    AddIssue,
    CloseProject,
    /// Timeline of the sheet on screen.
    History,
    /// The Sheet Log screen.
    SheetLog,
    /// Open / overdue / may-be-addressed comment counts.
    Comments(String),
    Search,
    /// Search result `n`.
    Hit(usize),
    ClearSearch,
    Issue(u64),
    Reread(u64),
    RemoveIssue(u64),
    /// Show / hide the issue's page-by-page sheet list.
    SheetsToggle(u64),
    /// Pages without a number or with a duplicate: click to fix.
    SheetWarn(u64, String),
    /// Page `n` of the issue (index into its sheets).
    IssueSheet(u64, usize),
    /// Column titles of the sheet table.
    SheetHead,
    /// "2 new issue folders" (click: add them all).
    FoundHead(String),
    /// A new issue folder (click: add it).
    Found(usize),
    Summary(String),
    Sheet(Change),
    ToggleSame(usize),
    /// "Changes since ...": the report's summary line.
    ReportHeader(String),
    /// Changed sheet `n` of issue's report.
    ReportSheet(u64, usize),
    /// Change `k` of changed sheet `n`.
    ReportChip(u64, usize, usize),
    ExportReport(u64),
    /// "Cost of change since ... ▾" (click: choose the issue to compare with).
    CostHeader(u64, String),
    /// Group `n` of issue's cost of change.
    CostRow(u64, usize),
    CostTotal(String),
    ExportCost(u64),
}

impl App {
    // ------------------------------------------------------------ layout

    /// Rows of the Project tab and the content height.
    pub(super) fn project_rows(&self, c: &RectF, scroll: f32) -> (Vec<(PRow, RectF)>, f32) {
        let s = self.s();
        let mut rows = Vec::new();
        let mut y = c.t + 8.0 * s - scroll;
        let btn = |y: f32| RectF::new(c.l + 10.0 * s, y, c.r - 10.0 * s, y + 32.0 * s);
        let Some(p) = &self.project else {
            rows.push((PRow::NewProject, btn(y)));
            y += 40.0 * s;
            rows.push((PRow::OpenProject, btn(y)));
            y += 40.0 * s;
            if let Some(last) = self.settings.last_project.clone().filter(|l| l.exists()) {
                rows.push((PRow::Reopen(last), btn(y)));
                y += 40.0 * s;
            }
            return (rows, y + scroll - c.t + 140.0 * s);
        };
        // Project name line, then the buttons.
        y += 30.0 * s;
        let half = (c.w() - 26.0 * s) / 2.0;
        rows.push((PRow::AddIssue, RectF::new(c.l + 10.0 * s, y, c.l + 10.0 * s + half, y + 32.0 * s)));
        rows.push((PRow::CloseProject, RectF::new(c.r - 10.0 * s - half, y, c.r - 10.0 * s, y + 32.0 * s)));
        y += 40.0 * s;
        if !p.found.is_empty() {
            let n = p.found.len();
            rows.push((PRow::FoundHead(format!("{n} new issue folder{} in the project folder \u{2014} Add all", if n == 1 { "" } else { "s" })), RectF::new(c.l + 10.0 * s, y, c.r - 10.0 * s, y + 30.0 * s)));
            y += 34.0 * s;
            for k in 0..n {
                rows.push((PRow::Found(k), RectF::new(c.l + 14.0 * s, y, c.r - 10.0 * s, y + 40.0 * s)));
                y += 44.0 * s;
            }
            y += 4.0 * s;
        }
        if self.doc.is_some() && !p.data.issues.is_empty() {
            rows.push((PRow::History, RectF::new(c.l + 10.0 * s, y, c.r - 10.0 * s, y + 32.0 * s)));
            y += 40.0 * s;
        }
        if !p.data.issues.is_empty() {
            rows.push((PRow::SheetLog, RectF::new(c.l + 10.0 * s, y, c.r - 10.0 * s, y + 32.0 * s)));
            y += 40.0 * s;
            rows.push((PRow::Search, RectF::new(c.l + 10.0 * s, y, c.r - 10.0 * s, y + 32.0 * s)));
            y += 40.0 * s;
            if let Some((open, overdue, may)) = self.comment_stats().filter(|st| st.0 > 0) {
                let t = format!("Open comments: {open}   \u{00B7}   {overdue} overdue   \u{00B7}   {may} may be addressed");
                rows.push((PRow::Comments(t), RectF::new(c.l + 12.0 * s, y, c.r - 8.0 * s, y + 22.0 * s)));
                y += 26.0 * s;
            }
        }
        if let Some((_, hits)) = &p.search {
            for k in 0..hits.len().min(40) {
                rows.push((PRow::Hit(k), RectF::new(c.l + 6.0 * s, y, c.r - 6.0 * s, y + 40.0 * s)));
                y += 42.0 * s;
            }
            rows.push((PRow::ClearSearch, RectF::new(c.l + 12.0 * s, y, c.r - 8.0 * s, y + 22.0 * s)));
            y += 30.0 * s;
        }
        y += 6.0 * s;
        for iss in p.data.issues.iter().rev() {
            rows.push((PRow::Issue(iss.id), RectF::new(c.l + 6.0 * s, y, c.r - 6.0 * s, y + 44.0 * s)));
            y += 48.0 * s;
            if p.expanded != Some(iss.id) {
                continue;
            }
            let bw = 96.0 * s;
            rows.push((PRow::Reread(iss.id), RectF::new(c.l + 24.0 * s, y, c.l + 24.0 * s + bw, y + 24.0 * s)));
            rows.push((PRow::SheetsToggle(iss.id), RectF::new(c.l + 30.0 * s + bw, y, c.l + 30.0 * s + 2.0 * bw, y + 24.0 * s)));
            rows.push((PRow::RemoveIssue(iss.id), RectF::new(c.l + 36.0 * s + 2.0 * bw, y, c.l + 36.0 * s + 3.0 * bw, y + 24.0 * s)));
            y += 30.0 * s;
            if p.reading.contains(&iss.id) {
                continue;
            }
            // Pages that need a sheet number (or share one): fix before trusting the log.
            let (un, dups) = (iss.unnumbered(), iss.duplicates());
            if un + dups.len() > 0 {
                let mut parts = Vec::new();
                if un > 0 {
                    parts.push(format!("{un} page{} without a sheet number", if un == 1 { "" } else { "s" }));
                }
                if !dups.is_empty() {
                    parts.push(format!("{} used twice", dups.join(", ")));
                }
                rows.push((PRow::SheetWarn(iss.id, format!("\u{26A0} {}  \u{2014}  click to fix", parts.join("; "))), RectF::new(c.l + 20.0 * s, y, c.r - 8.0 * s, y + 22.0 * s)));
                y += 26.0 * s;
            }
            if p.sheet_list == Some(iss.id) {
                // In the order the PDFs came in; problem pages show in amber.
                rows.push((PRow::SheetHead, RectF::new(c.l + 20.0 * s, y, c.r - 8.0 * s, y + 20.0 * s)));
                y += 22.0 * s;
                for k in 0..iss.sheets.len() {
                    rows.push((PRow::IssueSheet(iss.id, k), RectF::new(c.l + 14.0 * s, y, c.r - 8.0 * s, y + 24.0 * s)));
                    y += 26.0 * s;
                }
                y += 6.0 * s;
            }
            let reg = p.data.register(iss.id);
            let count = |f: fn(&Change) -> bool| reg.iter().filter(|c| f(c)).count();
            let (a, r, n, same) = (
                count(|c| matches!(c, Change::Added(_))),
                count(|c| matches!(c, Change::Removed(_))),
                count(|c| matches!(c, Change::Renamed { .. })),
                count(|c| matches!(c, Change::Same(_))),
            );
            let first = p.data.previous(iss.id).is_none();
            let summary = if reg.is_empty() {
                "No sheets were found in this issue's PDFs.".to_string()
            } else if first {
                format!("{} sheets (the first issue)", reg.len())
            } else if iss.partial() {
                format!("+{a} added   ~{n} renamed   {same} reissued unchanged   (partial issue)")
            } else {
                format!("+{a} added   ~{n} renamed   \u{2212}{r} removed   {same} unchanged")
            };
            rows.push((PRow::Summary(summary), RectF::new(c.l + 24.0 * s, y, c.r - 8.0 * s, y + 22.0 * s)));
            y += 26.0 * s;
            for ch in reg.iter().filter(|c| first || p.show_same || !matches!(c, Change::Same(_))) {
                rows.push((PRow::Sheet(ch.clone()), RectF::new(c.l + 20.0 * s, y, c.r - 8.0 * s, y + 24.0 * s)));
                y += 26.0 * s;
            }
            if !first && same > 0 {
                rows.push((PRow::ToggleSame(same), RectF::new(c.l + 24.0 * s, y, c.r - 8.0 * s, y + 22.0 * s)));
                y += 28.0 * s;
            }
            // The issue report: what changed on the drawings.
            if let Some(prev) = p.data.previous(iss.id) {
                let line = match self.report_of(iss.id) {
                    Some((r, Some((done, total)))) => format!("Comparing sheets with {}\u{2026} {done} of {total}  ({} changed so far)", prev.name, r.changed().count()),
                    Some((r, None)) => {
                        let fails = if r.failed.is_empty() { String::new() } else { format!(", {} not compared", r.failed.len()) };
                        let clouds = if r.uses_clouds() {
                            format!("\nCloud check: {} not clouded, {} empty cloud{}", r.unclouded(), r.empty_clouds(), if r.empty_clouds() == 1 { "" } else { "s" })
                        } else {
                            "\nNo revision clouds found".to_string()
                        };
                        let n = r.carried();
                        let carried = if n.measures + n.markups == 0 {
                            String::new()
                        } else {
                            format!("\nCarried forward: {} takeoffs, {} markups ({} to review)", n.measures, n.markups, n.review)
                        };
                        format!("Drawing changes since {}: {} of {} sheets, {} changes{fails}{clouds}{carried}", prev.name, r.changed().count(), r.sheets.len(), r.change_count())
                    }
                    None => format!("Drawing changes since {}: waiting\u{2026}", prev.name),
                };
                y += 4.0 * s;
                let lines = line.lines().count().max(1) as f32;
                rows.push((PRow::ReportHeader(line), RectF::new(c.l + 16.0 * s, y, c.r - 8.0 * s, y + (10.0 + 18.0 * lines) * s)));
                y += (14.0 + 18.0 * lines) * s;
                if let Some((r, _)) = self.report_of(iss.id) {
                    let th = 64.0 * s;
                    for (n, d) in r.changed().enumerate() {
                        let row = RectF::new(c.l + 16.0 * s, y, c.r - 8.0 * s, y + th + 8.0 * s);
                        // Chips for each change, right of the thumbnail.
                        let (mut cx, cy) = (row.l + 104.0 * s, row.t + 42.0 * s);
                        for k in 0..d.design_changes().count().min(12) {
                            let cw = if k + 1 >= 10 { 26.0 } else { 20.0 } * s;
                            if cx + cw > row.r - 4.0 * s {
                                break;
                            }
                            rows.push((PRow::ReportChip(iss.id, n, k), RectF::new(cx, cy, cx + cw, cy + 20.0 * s)));
                            cx += cw + 4.0 * s;
                        }
                        rows.push((PRow::ReportSheet(iss.id, n), row));
                        y += th + 12.0 * s;
                    }
                    if self.report_of(iss.id).is_some_and(|(_, prog)| prog.is_none()) {
                        rows.push((PRow::ExportReport(iss.id), RectF::new(c.l + 24.0 * s, y, c.l + 190.0 * s, y + 26.0 * s)));
                        y += 34.0 * s;
                    }
                }
                // Cost of change: takeoff quantities, this set vs an earlier one.
                if let (Some(base), Some(groups)) = (self.cost_base(iss.id).and_then(|b| p.data.issue(b)), self.cost_of_change(iss.id)) {
                    y += 4.0 * s;
                    rows.push((PRow::CostHeader(iss.id, format!("Cost of change since {} \u{25BE}", base.name)), RectF::new(c.l + 16.0 * s, y, c.r - 8.0 * s, y + 28.0 * s)));
                    y += 30.0 * s;
                    let changed: Vec<usize> = groups.iter().enumerate().filter(|(_, g)| !g.unchanged()).map(|(k, _)| k).collect();
                    for k in &changed {
                        rows.push((PRow::CostRow(iss.id, *k), RectF::new(c.l + 20.0 * s, y, c.r - 8.0 * s, y + 22.0 * s)));
                        y += 24.0 * s;
                    }
                    let total = if groups.is_empty() {
                        "No takeoffs on these sets yet".to_string()
                    } else if changed.is_empty() {
                        "Takeoff quantities unchanged".to_string()
                    } else if groups.iter().any(|g| g.priced()) {
                        format!("Total  {}", crate::costdiff::fmt_delta_money(groups.iter().map(|g| g.d_cost()).sum()))
                    } else {
                        "Add unit prices to the groups to see the cost".to_string()
                    };
                    rows.push((PRow::CostTotal(total), RectF::new(c.l + 20.0 * s, y, c.r - 8.0 * s, y + 22.0 * s)));
                    y += 26.0 * s;
                    if !groups.is_empty() {
                        rows.push((PRow::ExportCost(iss.id), RectF::new(c.l + 24.0 * s, y, c.l + 236.0 * s, y + 26.0 * s)));
                        y += 34.0 * s;
                    }
                }
            }
            y += 6.0 * s;
        }
        (rows, y + scroll - c.t + 40.0 * s)
    }

    // ---------------------------------------------------------- painting

    pub(super) fn paint_project_tab(&self, c: &RectF, scroll: f32) {
        let s = self.s();
        let (mx, my) = (self.mouse.0 as f32, self.mouse.1 as f32);
        let hover = |r: &RectF| self.over_panel(mx, my) && r.contains_pt(mx, my);
        let (rows, _) = self.project_rows(c, scroll);
        if let Some(p) = &self.project {
            let t = c.t + 8.0 * s - scroll;
            let n = p.data.issues.len();
            self.text(&p.data.name, &self.fonts.ui, &RectF::new(c.l + 12.0 * s, t, c.r - 90.0 * s, t + 24.0 * s), TEXT);
            self.text(&format!("{n} issue{}", if n == 1 { "" } else { "s" }), &self.fonts.ui_right, &RectF::new(c.r - 100.0 * s, t, c.r - 12.0 * s, t + 24.0 * s), TEXT_DIM);
        }
        // Chips sit on top of their sheet row: draw them last.
        let ordered = rows.iter().filter(|(row, _)| !matches!(row, PRow::ReportChip(..))).chain(rows.iter().filter(|(row, _)| matches!(row, PRow::ReportChip(..))));
        for (row, r) in ordered {
            if r.b < c.t || r.t > c.b {
                continue;
            }
            let button = |label: &str| {
                self.fill(r, if hover(r) { ACCENT } else { BTN_BG }, 1.0);
                self.text(label, &self.fonts.ui_center, r, TEXT);
            };
            match row {
                PRow::NewProject => button("New project\u{2026}"),
                PRow::OpenProject => button("Open project\u{2026}"),
                PRow::Reopen(path) => {
                    let name = path.file_name().map(|n| n.to_string_lossy().trim_end_matches(&format!(".{}", Project::EXT)).to_string()).unwrap_or_default();
                    button(&format!("Reopen \u{201C}{name}\u{201D}"))
                }
                PRow::AddIssue => button("Add issue\u{2026}"),
                PRow::CloseProject => button("Close project"),
                PRow::SheetLog => button(if self.sheet_log.is_some() { "Hide the Sheet Log   (Ctrl+L)" } else { "Sheet Log: every sheet \u{00D7} every issue   (Ctrl+L)" }),
                PRow::Search => button("Search comments and sheets in every issue\u{2026}"),
                PRow::Comments(t) => {
                    let warn = self.comment_stats().is_some_and(|st| st.1 + st.2 > 0);
                    self.text(t, &self.fonts.small, r, if warn { 0xf0a050 } else { TEXT_DIM });
                }
                PRow::Hit(k) => {
                    let Some(h) = self.project.as_ref().and_then(|p| p.search.as_ref()).and_then(|(_, v)| v.get(*k)) else { continue };
                    if hover(r) {
                        self.fill(r, 0x33373d, 1.0);
                    }
                    self.text(&h.text, &self.fonts.small, &RectF::new(r.l + 8.0 * s, r.t + 3.0 * s, r.r - 6.0 * s, r.t + 20.0 * s), TEXT);
                    let sub = if h.markup.is_some() { format!("{}  \u{00B7}  {}  \u{00B7}  {}", h.issue, h.sheet, h.detail) } else { h.detail.clone() };
                    self.text(&sub, &self.fonts.small, &RectF::new(r.l + 8.0 * s, r.t + 20.0 * s, r.r - 6.0 * s, r.b - 2.0 * s), TEXT_DIM);
                }
                PRow::ClearSearch => {
                    let n = self.project.as_ref().and_then(|p| p.search.as_ref()).map(|(q, v)| format!("{} result{} for \u{201C}{q}\u{201D}  \u{00B7}  clear", v.len(), if v.len() == 1 { "" } else { "s" })).unwrap_or_default();
                    self.text(&n, &self.fonts.small, r, if hover(r) { TEXT } else { ACCENT });
                }
                PRow::History => button(if self.history.is_some() { "Hide sheet history   (Ctrl+H)" } else { "This sheet's history\u{2026}   (Ctrl+H)" }),
                PRow::Reread(_) => {
                    self.fill(r, if hover(r) { ACCENT } else { BTN_BG }, 1.0);
                    self.text("Read again", &self.fonts.ui_center, r, TEXT);
                }
                PRow::RemoveIssue(_) => {
                    self.fill(r, if hover(r) { 0x8a2a2a } else { BTN_BG }, 1.0);
                    self.text("Remove", &self.fonts.ui_center, r, TEXT);
                }
                PRow::Issue(id) => {
                    let Some(p) = &self.project else { continue };
                    let Some(iss) = p.data.issue(*id) else { continue };
                    let open = p.expanded == Some(*id);
                    if open || hover(r) {
                        self.fill(r, if open { 0x3d2a2a } else { 0x33373d }, 1.0);
                    }
                    if open {
                        self.fill(&RectF::new(r.l, r.t, r.l + 3.0 * s, r.b), ACCENT, 1.0);
                    }
                    let arrow = if open { "\u{25BE}" } else { "\u{25B8}" };
                    self.text(&format!("{arrow}  {}", iss.name), &self.fonts.ui, &RectF::new(r.l + 10.0 * s, r.t + 3.0 * s, r.r - 8.0 * s, r.t + 23.0 * s), TEXT);
                    let sheets = if p.reading.contains(id) {
                        "reading sheets\u{2026}".to_string()
                    } else {
                        let fix = iss.unnumbered() + iss.duplicates().len();
                        format!("{} sheets{}", iss.used().count(), if fix > 0 { format!("  \u{26A0} {fix} to fix") } else { String::new() })
                    };
                    let sub = format!("{}  \u{00B7}  {}  \u{00B7}  {sheets}", iss.short_kind(), iss.date);
                    self.text(&sub, &self.fonts.small, &RectF::new(r.l + 26.0 * s, r.t + 23.0 * s, r.r - 8.0 * s, r.b - 2.0 * s), TEXT_DIM);
                }
                PRow::Summary(t) => self.text(t, &self.fonts.small, r, TEXT_DIM),
                PRow::SheetsToggle(id) => {
                    let open = self.project.as_ref().is_some_and(|p| p.sheet_list == Some(*id));
                    self.fill(r, if hover(r) || open { ACCENT } else { BTN_BG }, 1.0);
                    self.text(if open { "Hide sheets" } else { "Sheets\u{2026}" }, &self.fonts.ui_center, r, TEXT);
                }
                PRow::SheetWarn(_, t) => self.text(t, &self.fonts.small, r, if hover(r) { TEXT } else { 0xf0a050 }),
                PRow::SheetHead => {
                    self.text("Sheet #", &self.fonts.small, &RectF::new(r.l, r.t + 3.0 * s, r.l + 80.0 * s, r.b), TEXT_DIM);
                    self.text("Sheet name   (click a row, then F2 to edit; Tab between cells)", &self.fonts.small, &RectF::new(r.l + (super::sheettable::NUM_W - 2.0) * s, r.t + 3.0 * s, r.r, r.b), TEXT_DIM);
                }
                PRow::FoundHead(t) => {
                    self.fill(r, if hover(r) { ACCENT } else { 0x2a3a2a }, 1.0);
                    self.text(t, &self.fonts.ui_center, r, TEXT);
                }
                PRow::Found(k) => {
                    let Some(f) = self.project.as_ref().and_then(|p| p.found.get(*k)) else { continue };
                    if hover(r) {
                        self.fill(r, 0x33373d, 1.0);
                    }
                    self.text(&format!("+  {}", f.name), &self.fonts.small, &RectF::new(r.l + 6.0 * s, r.t + 3.0 * s, r.r - 4.0 * s, r.t + 20.0 * s), TEXT);
                    let pi = &f.parsed;
                    let mut bits = Vec::new();
                    if let Some(n) = pi.seq {
                        bits.push(format!("Issue #{n}"));
                    }
                    if let Some(ph) = pi.phase {
                        bits.push(match pi.percent {
                            Some(pc) => format!("{} {pc}%", ph.short()),
                            None => ph.short().to_string(),
                        });
                    }
                    match (pi.kind, pi.number) {
                        (crate::project::IssueKind::Delta, Some(n)) => bits.push(format!("Delta {n}")),
                        (crate::project::IssueKind::Addendum, Some(n)) => bits.push(format!("Addendum {n}")),
                        _ => {}
                    }
                    bits.push(pi.date.clone().unwrap_or_else(|| "no date in the name: will ask".into()));
                    bits.push(format!("{} PDF{}", f.files.len(), if f.files.len() == 1 { "" } else { "s" }));
                    self.text(&bits.join("  \u{00B7}  "), &self.fonts.small, &RectF::new(r.l + 22.0 * s, r.t + 20.0 * s, r.r - 4.0 * s, r.b - 2.0 * s), TEXT_DIM);
                }
                PRow::IssueSheet(id, k) => {
                    self.paint_sheet_row(*id, *k, r, hover(r));
                }
                PRow::Sheet(ch) => {
                    if hover(r) {
                        self.fill(r, 0x33373d, 1.0);
                    }
                    let (mark, color, label) = match ch {
                        Change::Added(sh) => ("+", 0x5cc46a, sh.label()),
                        Change::Removed(sh) => ("\u{2212}", 0xe06666, sh.label()),
                        Change::Renamed { old, new } => ("~", 0xe0b050, format!("{}   (was {})", new.label(), old.title.clone().unwrap_or_default())),
                        Change::Same(sh) => ("=", TEXT_DIM, sh.label()),
                    };
                    self.text(mark, &self.fonts.ui_center, &RectF::new(r.l, r.t, r.l + 18.0 * s, r.b), color);
                    self.text(&label, &self.fonts.small, &RectF::new(r.l + 22.0 * s, r.t + 4.0 * s, r.r - 4.0 * s, r.b), if matches!(ch, Change::Removed(_)) { TEXT_DIM } else { TEXT });
                }
                PRow::ReportHeader(t) => {
                    self.fill(&RectF::new(r.l, r.t, r.r, r.t + 1.0), 0x4a4f55, 1.0);
                    self.text(t, &self.fonts.perf, &RectF::new(r.l, r.t + 6.0 * s, r.r, r.b), TEXT);
                }
                PRow::ReportSheet(id, n) => {
                    let Some(p) = &self.project else { continue };
                    let Some(d) = self.report_of(*id).and_then(|(rep, _)| rep.changed().nth(*n)) else { continue };
                    if hover(r) {
                        self.fill(r, 0x33373d, 1.0);
                    }
                    let tr = RectF::new(r.l + 4.0 * s, r.t + 4.0 * s, r.l + 96.0 * s, r.b - 4.0 * s);
                    self.fill(&tr, 0xffffff, 1.0);
                    if let Some(t) = p.thumbs.get(&(*id, d.new.key())) {
                        self.paint_thumb(t, &tr);
                    }
                    let k = d.design_changes().count();
                    let (add, rem): (u32, u32) = (d.design_changes().map(|c| c.added).sum(), d.design_changes().map(|c| c.removed).sum());
                    let mut kind = match (add > 0, rem > 0) {
                        (true, false) => "added work".to_string(),
                        (false, true) => "removed work".to_string(),
                        (true, true) => "added and removed".to_string(),
                        _ => String::new(),
                    };
                    let uses = self.report_of(*id).is_some_and(|(rep, _)| rep.uses_clouds());
                    let unclouded = d.changes.iter().filter(|c| c.unclouded()).count();
                    if uses && unclouded > 0 {
                        kind = format!("{unclouded} not clouded");
                    }
                    if !d.empty_clouds.is_empty() {
                        kind = format!("{kind}{}{} empty cloud{}", if kind.is_empty() { "" } else { ", " }, d.empty_clouds.len(), if d.empty_clouds.len() == 1 { "" } else { "s" });
                    }
                    let deltas = d.deltas();
                    if !deltas.is_empty() {
                        kind = format!("\u{0394}{}  {kind}", deltas.join(","));
                    }
                    self.text(&d.new.label(), &self.fonts.small, &RectF::new(r.l + 104.0 * s, r.t + 4.0 * s, r.r - 4.0 * s, r.t + 22.0 * s), TEXT);
                    self.text(&format!("{k} change{}  \u{00B7}  {kind}", if k == 1 { "" } else { "s" }), &self.fonts.small, &RectF::new(r.l + 104.0 * s, r.t + 21.0 * s, r.r - 4.0 * s, r.t + 39.0 * s), TEXT_DIM);
                }
                PRow::ReportChip(id, n, k) => {
                    // Amber: a change outside every cloud.
                    let warn = self
                        .report_of(*id)
                        .filter(|(rep, _)| rep.uses_clouds())
                        .and_then(|(rep, _)| rep.changed().nth(*n).and_then(|d| d.design_changes().nth(*k)).map(|c| c.unclouded()))
                        .unwrap_or(false);
                    self.fill(r, if hover(r) { ACCENT } else if warn { 0x8a6a1a } else { 0x4a3030 }, 1.0);
                    self.text(&(k + 1).to_string(), &self.fonts.ui_center, r, TEXT);
                }
                PRow::ExportReport(_) => button("Export report (PDF)\u{2026}"),
                PRow::ExportCost(_) => button("Export cost of change (Excel)\u{2026}"),
                PRow::CostHeader(_, t) => {
                    self.fill(&RectF::new(r.l, r.t, r.r, r.t + 1.0), 0x4a4f55, 1.0);
                    self.text(t, &self.fonts.perf, &RectF::new(r.l, r.t + 6.0 * s, r.r, r.b), if hover(r) { ACCENT } else { TEXT });
                }
                PRow::CostRow(id, k) => {
                    let Some(g) = self.cost_of_change(*id).and_then(|v| v.get(*k).cloned()) else { continue };
                    self.fill(&RectF::new(r.l, r.t + 6.0 * s, r.l + 10.0 * s, r.t + 16.0 * s), g.color, 1.0);
                    self.text(&g.group, &self.fonts.small, &RectF::new(r.l + 16.0 * s, r.t + 3.0 * s, r.l + 110.0 * s, r.b), TEXT);
                    let money = if g.priced() { crate::costdiff::fmt_delta_money(g.d_cost()) } else { String::new() };
                    self.text(&g.describe(self.settings.units_default), &self.fonts.small, &RectF::new(r.l + 112.0 * s, r.t + 3.0 * s, r.r - 84.0 * s, r.b), TEXT_DIM);
                    self.text(&money, &self.fonts.ui_right, &RectF::new(r.r - 90.0 * s, r.t, r.r - 2.0 * s, r.b), if g.d_cost() > 0.0 { 0xf0a050 } else { 0x5cc46a });
                }
                PRow::CostTotal(t) => self.text(t, &self.fonts.ui, &RectF::new(r.l + 16.0 * s, r.t, r.r - 2.0 * s, r.b), TEXT),
                PRow::ToggleSame(n) => {
                    let show = self.project.as_ref().is_some_and(|p| p.show_same);
                    let t = if show { "Hide unchanged sheets".to_string() } else { format!("Show {n} unchanged sheets") };
                    self.text(&t, &self.fonts.small, r, if hover(r) { TEXT } else { ACCENT });
                }
            }
        }
        if self.project.as_ref().is_some_and(|p| p.data.issues.is_empty()) {
            let y = rows.last().map(|(_, r)| r.b).unwrap_or(c.t) + 14.0 * s;
            self.text(
                "Add each issue as it arrives (DD set, 100% CD, Bulletin 4\u{2026}) with its date and phase. Red-Beam reads every sheet's number and title and shows what changed from issue to issue.",
                &self.fonts.perf,
                &RectF::new(c.l + 12.0 * s, y, c.r - 10.0 * s, y + 90.0 * s),
                TEXT_DIM,
            );
        } else if self.project.is_none() {
            let y = rows.last().map(|(_, r)| r.b).unwrap_or(c.t) + 14.0 * s;
            self.text(
                "A project keeps every issue of a job's drawings (DD set, CD set, bulletins, ASIs) and the sheet register between them. Its file is saved in the project's folder; your PDFs are never changed.",
                &self.fonts.perf,
                &RectF::new(c.l + 12.0 * s, y, c.r - 10.0 * s, y + 90.0 * s),
                TEXT_DIM,
            );
        }
    }

    // ------------------------------------------------------------ clicks

    pub(super) fn project_tab_click(&mut self, c: &RectF, scroll: f32, x: f32, y: f32) {
        let hit = self.project_rows(c, scroll).0.into_iter().find(|(_, r)| r.contains_pt(x, y));
        // Anything but the selected sheet row ends its selection.
        if !matches!(hit, Some((PRow::IssueSheet(id, k), _)) if self.sheet_sel == Some((id, k))) {
            self.sheet_click_elsewhere();
        }
        let Some((row, _)) = hit else { return };
        match row {
            PRow::NewProject => self.pending_project_dialog = Some(false),
            PRow::OpenProject => self.pending_project_dialog = Some(true),
            PRow::Reopen(path) => self.open_project(path),
            PRow::AddIssue => self.pending_menu = Some(MenuKind::AddIssue),
            PRow::History => self.toggle_history(),
            PRow::SheetLog => self.toggle_sheet_log(),
            PRow::Search => self.ask_project_search(),
            PRow::Comments(_) => {}
            PRow::Hit(k) => {
                if let Some(h) = self.project.as_ref().and_then(|p| p.search.as_ref()).and_then(|(_, v)| v.get(k).cloned()) {
                    self.open_hit(&h);
                }
            }
            PRow::ClearSearch => {
                if let Some(p) = self.project.as_mut() {
                    p.search = None;
                }
            }
            PRow::CloseProject => {
                self.cancel_reports();
                self.history = None;
                self.sheet_log = None;
                self.parked_log = None;
                self.project = None;
                self.settings.last_project = None;
                self.settings.save();
            }
            PRow::Issue(id) => {
                if let Some(p) = self.project.as_mut() {
                    p.expanded = if p.expanded == Some(id) { None } else { Some(id) };
                }
            }
            PRow::Reread(id) => self.read_issue_sheets(id),
            PRow::RemoveIssue(id) => {
                let date = self.project.as_ref().and_then(|p| p.data.issue(id)).map(|i| i.date.clone()).unwrap_or_default();
                if let Some(p) = self.project.as_mut() {
                    if let Some(r) = p.running.remove(&id) {
                        r.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    p.data.issues.retain(|i| i.id != id);
                    p.expanded = None;
                }
                self.invalidate_reports_after(&date);
                self.save_project();
                self.refresh_reports();
                self.status = Some("Issue removed from the project (its PDFs are untouched).".into());
            }
            PRow::Summary(_) | PRow::ReportHeader(_) => {}
            PRow::SheetsToggle(id) => {
                if let Some(p) = self.project.as_mut() {
                    p.sheet_list = if p.sheet_list == Some(id) { None } else { Some(id) };
                }
            }
            PRow::SheetWarn(id, _) => {
                // Show the list and select the first page to fix.
                let first = self.project.as_ref().and_then(|p| p.data.issue(id)).and_then(|iss| {
                    let dups = iss.duplicates();
                    iss.sheets.iter().position(|sh| !sh.skip && (sh.number.is_none() || sh.number.as_deref().is_some_and(|n| dups.contains(&crate::sheets::normalize(n)))))
                });
                if let Some(p) = self.project.as_mut() {
                    p.sheet_list = Some(id);
                }
                if let Some(k) = first {
                    self.select_sheet(id, k);
                }
            }
            PRow::IssueSheet(id, k) => {
                let r = self.project_rows(c, scroll).0.into_iter().find(|(row, _)| *row == PRow::IssueSheet(id, k)).map(|(_, r)| r).unwrap_or_default();
                match self.sheet_row_part(&r, x) {
                    2 => self.pending_menu = Some(MenuKind::SheetMenu(id, k)),
                    part if self.sheet_sel == Some((id, k)) => {
                        // Clicked the selected row again: edit that cell.
                        if self.sheet_edit.as_ref().is_some_and(|e| e.issue == id && e.index == k) {
                            if let Some(e) = self.sheet_edit.as_mut() {
                                e.field = part;
                            }
                        } else {
                            self.start_sheet_edit(part);
                        }
                    }
                    _ => self.select_sheet(id, k),
                }
            }
            PRow::SheetHead => {}
            PRow::FoundHead(_) => {
                let n = self.project.as_ref().map(|p| p.found.len()).unwrap_or(0);
                // Oldest first, so issues number in order.
                for _ in 0..n {
                    if !self.add_found(0) {
                        break;
                    }
                }
            }
            PRow::Found(k) => {
                self.add_found(k);
            }
            PRow::ReportSheet(id, n) => self.open_report_change(id, n, 0),
            PRow::ReportChip(id, n, k) => self.open_report_change(id, n, k),
            PRow::ExportReport(id) => self.pending_export = Some(super::tools::ExportKind::IssueReport(id)),
            PRow::ExportCost(id) => self.pending_export = Some(super::tools::ExportKind::CostOfChange(id)),
            PRow::CostHeader(id, _) => self.pending_menu = Some(MenuKind::CostBase(id)),
            PRow::CostRow(..) | PRow::CostTotal(_) => {}
            PRow::ToggleSame(_) => {
                if let Some(p) = self.project.as_mut() {
                    p.show_same = !p.show_same;
                }
            }
            PRow::Sheet(ch) => {
                let sh = match &ch {
                    Change::Renamed { new, .. } => new.clone(),
                    other => other.sheet().clone(),
                };
                self.open_project_sheet(&sh);
            }
        }
        self.invalidate();
    }

    /// Open the PDF a sheet lives in, at that sheet.
    pub(super) fn open_project_sheet(&mut self, sh: &SheetRef) {
        let Some(folder) = self.project.as_ref().map(|p| p.folder()) else { return };
        let path = folder.join(&sh.file);
        if !path.exists() {
            self.pending_error = Some(format!("This sheet's PDF isn't there any more:\n{}", path.display()));
            return;
        }
        if self.doc.as_ref().is_some_and(|d| same_path(&d.path, &path)) {
            self.go_to_page(sh.page as i64);
        } else {
            self.open_at(path, sh.page);
        }
    }

    // ------------------------------------------------- project open/save

    /// "New project" picked a folder: ask for its name.
    pub fn new_project_in(&mut self, folder: PathBuf) {
        let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.prompt = Some(Prompt {
            title: "Project name".into(),
            hint: format!("Saved as \u{201C}<name>.{}\u{201D} in {}", Project::EXT, folder.display()),
            text: name,
            purpose: PromptFor::ProjectName { folder },
        });
        self.invalidate();
    }

    pub(super) fn create_project(&mut self, folder: PathBuf, name: String) {
        let name = name.trim().to_string();
        let clean: String = name.chars().map(|c| if r#"\/:*?"<>|"#.contains(c) { '-' } else { c }).collect();
        if clean.is_empty() {
            return;
        }
        let path = folder.join(format!("{clean}.{}", Project::EXT));
        if path.exists() {
            self.open_project(path);
            self.status = Some("A project with that name was already there; opened it.".into());
            return;
        }
        let data = Project::new(&name);
        if let Err(e) = data.save(&path) {
            self.pending_error = Some(format!("Could not create the project:\n{e}"));
            return;
        }
        self.set_project(path, data);
    }

    pub fn open_project(&mut self, path: PathBuf) {
        match Project::load(&path) {
            Ok(data) => {
                self.set_project(path, data);
                // Issues whose sheets were never read (closed mid-read), or
                // all of them when sheet numbers are now read better (pages
                // numbered by hand are kept).
                let stale = self.project.as_ref().is_some_and(|p| p.data.reader < crate::project::READER);
                if let Some(p) = self.project.as_mut() {
                    p.data.reader = crate::project::READER;
                }
                let unread: Vec<u64> = self.project.as_ref().map(|p| p.data.issues.iter().filter(|i| stale || i.sheets.is_empty()).map(|i| i.id).collect()).unwrap_or_default();
                for id in unread {
                    self.read_issue_sheets(id);
                }
                self.refresh_reports();
            }
            Err(e) => self.pending_error = Some(format!("Could not open the project:\n{e}")),
        }
    }

    fn set_project(&mut self, path: PathBuf, data: Project) {
        let expanded = data.issues.last().map(|i| i.id);
        self.cancel_reports();
        self.project = Some(OpenProject {
            path: path.clone(),
            data,
            expanded,
            show_same: false,
            reading: Vec::new(),
            sheet_list: None,
            found: Vec::new(),
            running: Default::default(),
            thumbs: Default::default(),
            cost_base: Default::default(),
            costs: Default::default(),
            gen: Default::default(),
            stats: Default::default(),
            search: None,
        });
        self.settings.last_project = Some(path);
        self.scan_issue_folders();
        self.settings.panel_open = true;
        self.settings.panel_tab = crate::settings::PanelTab::Project;
        self.settings.save();
        if self.fit != super::FitMode::None {
            self.apply_fit(self.fit);
        }
        self.invalidate();
    }

    pub(super) fn save_project(&mut self) {
        let Some(p) = &self.project else { return };
        p.costs.borrow_mut().clear();
        p.gen.set(p.gen.get() + 1);
        *p.stats.borrow_mut() = None;
        if let Err(e) = p.data.save(&p.path) {
            self.pending_error = Some(format!("Could not save the project:\n{e}"));
        }
    }

    // ------------------------------------------------------- add an issue

    pub(super) fn add_issue_items(&self) -> Vec<MenuItem> {
        vec![item(CMD_ADD_FILES, "Choose the issue's PDFs\u{2026}", false), item(CMD_ADD_FOLDER, "Choose a folder of PDFs\u{2026}", false)]
    }

    pub(super) fn add_issue_result(&mut self, cmd: usize) {
        self.pending_sheet_pick = Some(match cmd {
            CMD_ADD_FILES => super::SheetPick::IssueFiles,
            CMD_ADD_FOLDER => super::SheetPick::IssueFolder,
            _ => return,
        });
    }

    /// The issue's PDFs were chosen: ask for its name.
    pub(super) fn issue_files_picked(&mut self, files: Vec<PathBuf>, folder: Option<PathBuf>) {
        if self.project.is_none() {
            return;
        }
        let name = folder
            .as_deref()
            .or(files.first().map(PathBuf::as_path))
            .and_then(|p| p.file_stem())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.issue_draft = Some(IssueDraft { folder: None, files, name, phase: Phase::default(), kind: IssueKind::Set });
        // First: a full set, a delta or an addendum.
        self.pending_menu = Some(MenuKind::IssueType);
        self.invalidate();
    }

    pub(super) fn issue_type_items(&self) -> Vec<MenuItem> {
        let Some(p) = &self.project else { return Vec::new() };
        vec![
            item(CMD_KIND, "Set \u{2014} a full compiled set (Bid, Permit, Construction, 100% CD\u{2026})", false),
            item(CMD_KIND + 1, format!("Delta {} \u{2014} changed sheets, before 100% CD", p.data.next_number(IssueKind::Delta)), false),
            item(CMD_KIND + 2, format!("Addendum {} \u{2014} changed sheets, after 100% CD (RFIs, field)", p.data.next_number(IssueKind::Addendum)), false),
        ]
    }

    pub(super) fn issue_type_result(&mut self, cmd: usize) {
        let kind = match cmd {
            CMD_KIND => IssueKind::Set,
            c if c == CMD_KIND + 1 => IssueKind::Delta,
            c if c == CMD_KIND + 2 => IssueKind::Addendum,
            _ => {
                self.issue_draft = None;
                return;
            }
        };
        let Some(next) = self.project.as_ref().map(|p| p.data.next_number(kind)) else { return };
        let Some(d) = self.issue_draft.as_mut() else { return };
        d.kind = kind;
        let n = d.files.len();
        let (text, hint) = match kind {
            IssueKind::Set => (d.name.clone(), format!("{n} PDF{} \u{2014} e.g. \u{201C}Bid Set\u{201D}, \u{201C}Permit Set\u{201D}, \u{201C}Construction Set\u{201D}", if n == 1 { "" } else { "s" })),
            IssueKind::Delta => (format!("Delta {next}"), "Add what it's for if you like, e.g. \u{201C}Delta 12 \u{2013} HUD Responses\u{201D}".into()),
            IssueKind::Addendum => (format!("Addendum {next}"), "Add what it's for if you like, e.g. \u{201C}Addendum 2 \u{2013} RFI 5, 7\u{201D}".into()),
        };
        self.prompt = Some(Prompt { title: "Issue name".into(), hint, text, purpose: PromptFor::IssueName });
        self.invalidate();
    }

    pub(super) fn issue_named(&mut self, name: String) {
        let Some(d) = self.issue_draft.as_mut() else { return };
        let name = name.trim();
        if !name.is_empty() {
            d.name = name.to_string();
        }
        if d.kind == IssueKind::Set {
            d.phase = guess_phase(&d.name);
            self.pending_menu = Some(MenuKind::IssuePhase);
        } else {
            d.phase = Phase::Other;
            self.ask_issue_date();
        }
    }

    fn ask_issue_date(&mut self) {
        self.prompt = Some(Prompt {
            title: "Issue date".into(),
            hint: "The date on the set (YYYY-MM-DD or MM/DD/YYYY)".into(),
            text: today(),
            purpose: PromptFor::IssueDate,
        });
        self.invalidate();
    }

    // ------------------------------------------------- sheet assignment

    pub(super) fn sheet_menu_items(&self, id: u64, k: usize) -> Vec<MenuItem> {
        let Some(sh) = self.project.as_ref().and_then(|p| p.data.issue(id)).and_then(|i| i.sheets.get(k)) else { return Vec::new() };
        let mut v = vec![
            item(CMD_SHEET_OPEN, "Open this page", false),
            item(CMD_SHEET_ASSIGN, if sh.number.is_some() { "Change sheet number and title\u{2026}" } else { "Assign a sheet number\u{2026}" }, false),
        ];
        if sh.manual {
            v.push(item(CMD_SHEET_DETECTED, "Use the number read from the PDF", false));
        }
        v.push(sep());
        v.push(item(CMD_SHEET_SKIP, "Leave out \u{2014} not a drawing sheet (cover letter, transmittal)", sh.skip));
        v
    }

    pub(super) fn sheet_menu_result(&mut self, id: u64, k: usize, cmd: usize) {
        let Some(p) = self.project.as_ref() else { return };
        let folder = p.folder();
        let Some(sh) = p.data.issue(id).and_then(|i| i.sheets.get(k)).cloned() else { return };
        match cmd {
            CMD_SHEET_OPEN => self.open_project_sheet(&sh),
            CMD_SHEET_ASSIGN => {
                let cur = match (&sh.number, &sh.title) {
                    (Some(n), Some(t)) => format!("{n} {t}"),
                    (Some(n), None) => n.clone(),
                    _ => String::new(),
                };
                let file = sh.file.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                self.prompt = Some(Prompt {
                    title: format!("Sheet number for {file} page {}", sh.page + 1),
                    hint: "Number, then title, e.g. \u{201C}A-101 First Floor Plan\u{201D}".into(),
                    text: cur,
                    purpose: PromptFor::AssignSheet { issue: id, index: k },
                });
                // Show the page while you type its number.
                let path = folder.join(&sh.file);
                if path.exists() && !self.doc.as_ref().is_some_and(|d| same_path(&d.path, &path) && d.current == sh.page) {
                    self.open_project_sheet(&sh);
                }
            }
            CMD_SHEET_DETECTED => {
                self.change_sheet(id, k, |s| s.manual = false);
                self.read_issue_sheets(id);
            }
            CMD_SHEET_SKIP => self.change_sheet(id, k, |s| s.skip = !s.skip),
            _ => {}
        }
        self.invalidate();
    }

    /// The typed "A-101 First Floor Plan": false (ask again) if it doesn't
    /// start with a sheet number.
    pub(super) fn assign_sheet(&mut self, id: u64, k: usize, text: &str) -> bool {
        let n = crate::sheets::parse_label(text);
        let Some(number) = n.number else { return false };
        self.change_sheet(id, k, |s| {
            s.number = Some(number);
            s.title = n.title;
            s.manual = true;
            s.skip = false;
        });
        true
    }

    /// Change one page of an issue by hand; the reports from this issue
    /// on are made again.
    pub(super) fn change_sheet(&mut self, id: u64, k: usize, f: impl FnOnce(&mut SheetRef)) {
        let Some(p) = self.project.as_mut() else { return };
        let Some(iss) = p.data.issues.iter_mut().find(|i| i.id == id) else { return };
        let Some(sh) = iss.sheets.get_mut(k) else { return };
        f(sh);
        let date = iss.date.clone();
        self.invalidate_reports_after(&date);
        self.save_project();
        self.refresh_reports();
    }

    pub(super) fn phase_items(&self) -> Vec<MenuItem> {
        let cur = self.issue_draft.as_ref().map(|d| d.phase).unwrap_or_default();
        let mut v: Vec<MenuItem> = Phase::ALL.iter().enumerate().map(|(i, p)| item(CMD_PHASE + i, p.name(), *p == cur)).collect();
        v.insert(6, sep());
        v
    }

    pub(super) fn phase_result(&mut self, cmd: usize) {
        let Some(phase) = cmd.checked_sub(CMD_PHASE).and_then(|i| Phase::ALL.get(i)).copied() else {
            self.issue_draft = None;
            return;
        };
        if let Some(d) = self.issue_draft.as_mut() {
            d.phase = phase;
        }
        self.ask_issue_date();
    }

    /// Returns false (and re-asks) if the date can't be read.
    pub(super) fn issue_dated(&mut self, text: String) -> bool {
        let Some(date) = parse_date(&text) else { return false };
        let Some(d) = self.issue_draft.take() else { return true };
        let folder = d.folder.clone();
        if let Some(id) = self.add_issue_now(d.name, date, d.phase, d.kind, d.files) {
            if let Some(i) = self.project.as_mut().and_then(|p| p.data.issues.iter_mut().find(|i| i.id == id)) {
                i.folder = folder;
            }
            self.save_project();
        }
        true
    }

    /// Add an issue and start reading its sheets.
    pub(super) fn add_issue_now(&mut self, name: String, date: String, phase: Phase, kind: IssueKind, files: Vec<PathBuf>) -> Option<u64> {
        let p = self.project.as_mut()?;
        let folder = p.folder();
        let id = p.data.add_issue_kind(&folder, &name, &date, phase, kind, files);
        p.expanded = Some(id);
        self.save_project();
        self.read_issue_sheets(id);
        Some(id)
    }

    /// Look for subfolders of the project folder that hold PDFs and aren't
    /// an issue yet: each is a new issue (named by the project convention,
    /// "Issue #003 - DD - 050 - 230315 (Delta - 04)").
    pub(super) fn scan_issue_folders(&mut self) {
        let Some(p) = self.project.as_mut() else { return };
        let folder = p.folder();
        let Ok(rd) = std::fs::read_dir(&folder) else { return };
        let mut found = Vec::new();
        let mut dirs: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|d| d.is_dir()).collect();
        dirs.sort_by_key(|d| crate::sheets::natural_key(&d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()));
        for d in dirs {
            let rel = d.strip_prefix(&folder).map(Path::to_path_buf).unwrap_or(d.clone());
            let used = p.data.issues.iter().any(|i| i.folder.as_ref() == Some(&rel) || i.files.iter().any(|f| f.starts_with(&rel)));
            if used {
                continue;
            }
            let mut files = Vec::new();
            pdfs_under(&d, &mut files, 0);
            if files.is_empty() {
                continue;
            }
            let name = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let parsed = crate::project::parse_issue_folder(&name);
            found.push(FoundFolder { rel, name, parsed, files });
        }
        // Oldest first: by date in the name, else by issue number, else name.
        found.sort_by_key(|a| (a.parsed.date.clone(), a.parsed.seq));
        p.found = found;
        self.invalidate();
    }

    /// Add found folder `k` as an issue: straight away when its name gives
    /// the date, else by asking (type, name, date). False if it asked.
    pub(super) fn add_found(&mut self, k: usize) -> bool {
        let Some(p) = self.project.as_mut() else { return false };
        if k >= p.found.len() {
            return false;
        }
        let f = p.found.remove(k);
        let base = p.folder();
        let Some(date) = f.parsed.date.clone() else {
            self.issue_files_picked(f.files.clone(), Some(base.join(&f.rel)));
            if let Some(d) = self.issue_draft.as_mut() {
                d.folder = Some(f.rel.clone());
                d.name = f.name.clone();
            }
            return false;
        };
        let phase = f.parsed.phase.unwrap_or_else(|| guess_phase(&f.name));
        let Some(id) = self.add_issue_now(f.name.clone(), date, phase, f.parsed.kind, f.files.clone()) else { return false };
        if let Some(p) = self.project.as_mut() {
            if let Some(i) = p.data.issues.iter_mut().find(|i| i.id == id) {
                i.folder = Some(f.rel.clone());
                i.seq = f.parsed.seq;
                i.percent = f.parsed.percent;
                if f.parsed.number.is_some() {
                    i.number = f.parsed.number;
                }
            }
        }
        self.save_project();
        true
    }

    /// Read the sheet numbers and titles of an issue's PDFs, in the background.
    pub(super) fn read_issue_sheets(&mut self, id: u64) {
        let Some(p) = self.project.as_mut() else { return };
        let Some(iss) = p.data.issue(id) else { return };
        if p.reading.contains(&id) {
            return;
        }
        if !crate::pdfium::available() {
            self.pending_error = Some("Reading sheet names needs the PDFium engine.".into());
            return;
        }
        let folder = p.folder();
        let files = iss.files.clone();
        p.reading.push(id);
        let (tx, proj, hwnd) = (self.project_ch.tx.clone(), p.path.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            let r = read_sheets(&folder, &files);
            let _ = tx.send((proj, id, r));
            unsafe {
                let _ = PostMessageW(Some(windows::Win32::Foundation::HWND(hwnd as *mut _)), WM_APP_BG, WPARAM(0), LPARAM(0));
            }
        });
        self.invalidate();
    }

    /// Sheets read in the background arrived.
    pub(super) fn on_project_msgs(&mut self) {
        while let Ok((proj, id, result)) = self.project_ch.rx.try_recv() {
            let Some(p) = self.project.as_mut().filter(|p| same_path(&p.path, &proj)) else { continue };
            p.reading.retain(|x| *x != id);
            match result {
                Ok(sheets) => {
                    let n = sheets.len();
                    let mut date = None;
                    if let Some(iss) = p.data.issues.iter_mut().find(|i| i.id == id) {
                        // Keep pages numbered or left out by hand.
                        iss.merge_read(sheets);
                        date = Some(iss.date.clone());
                        self.status = Some(format!("{}: {n} sheets read", iss.name));
                    }
                    // Names typed for these sheets in earlier issues carry over.
                    p.data.apply_renames();
                    // This issue's report and the ones after it are stale.
                    if let Some(d) = date {
                        self.invalidate_reports_after(&d);
                    }
                    self.save_project();
                    self.refresh_reports();
                }
                Err(e) => self.pending_error = Some(format!("Could not read the issue's sheets:\n{e}")),
            }
            self.invalidate();
        }
    }

    pub(super) fn project_busy(&self) -> bool {
        self.project.as_ref().is_some_and(|p| !p.reading.is_empty()) || self.reports_busy()
    }
}

/// Number and title of every page of the issue's files. Files are stored
/// relative to the project folder (or absolute when outside it).
fn read_sheets(folder: &Path, files: &[PathBuf]) -> Result<Vec<SheetRef>, String> {
    let mut out = Vec::new();
    for f in files {
        let names = crate::pdfium::sheet_names(&folder.join(f)).map_err(|e| format!("{}: {e}", f.display()))?;
        // A one-sheet PDF is usually named after its sheet ("A-101 Floor Plan.pdf").
        let single = names.len() == 1;
        let from_name = f.file_stem().map(|s| crate::sheets::parse_label(&s.to_string_lossy().replace('_', " "))).filter(|n| single && n.number.is_some()).unwrap_or_default();
        out.extend(names.into_iter().enumerate().map(|(i, (label, guess))| SheetRef {
            file: f.clone(),
            page: i as u32,
            // Bookmarks first, then the file name, then the title block.
            from: if label.number.is_some() {
                crate::project::NumSource::Bookmark
            } else if from_name.number.is_some() {
                crate::project::NumSource::FileName
            } else if guess.is_some() {
                crate::project::NumSource::TitleBlock
            } else {
                crate::project::NumSource::Unknown
            },
            number: label.number.clone().or(from_name.number.clone()).or(guess),
            title: label.title.or(from_name.title.clone()),
            manual: false,
            skip: false,
        }));
    }
    Ok(out)
}
