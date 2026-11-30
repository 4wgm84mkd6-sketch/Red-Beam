//! CI smoke test: `RedBeam.exe --smoke <pdf> <out dir>` opens the PDF,
//! steps through the main screens, saves a PNG of the window after each
//! step (once rendering has settled), writes smoke.log and exits with 0.
//! A panic, a crash or a step that never settles fails the CI run, and the
//! screenshots are uploaded so the UI can be checked without a Windows PC.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use windows::Win32::UI::WindowsAndMessaging::{PostQuitMessage, SetTimer};

use super::tools::Tool;
use super::App;
use crate::markup::MKind;
use crate::settings::PanelTab;
use crate::takeoff::{Kind, Scale};

pub const TIMER_SMOKE: usize = 3;

const STEPS: [&str; 41] = [
    "01-open",
    "02-pages-list",
    "03-thumbs-discipline",
    "04-format-bar",
    "05-takeoff-quantities",
    "06-text-prompt",
    "07-help",
    "08-compare-overlay",
    "09-compare-side",
    "10-import-bluebeam",
    "11-imported-quantities",
    "12-password-prompt",
    "13-password-opened",
    "14-layers",
    "15-layer-hidden",
    "16-ocr-scanned",
    "17-ocr-find",
    "18-auto-area",
    "19-auto-count",
    "20-auto-results",
    "21-new-measures",
    "22-measure-results",
    "23-custom-columns",
    "24-excel-link",
    "25-markups-list",
    "26-markup-extras",
    "27-snapshot-presets",
    "28-project-register",
    "29-report-jump",
    "30-cloud-check",
    "31-sheet-history",
    "32-history-first",
    "33-cost-of-change",
    "34-comment-tracking",
    "35-delta-sheets",
    "36-assign-sheet",
    "37-sheet-log",
    "38-log-cell",
    "38b-log-arrows",
    "39-issue-folder",
    "40-sheet-edit",
];

pub struct Smoke {
    pdf: PathBuf,
    out: PathBuf,
    step: usize,
    idle_since: Option<Instant>,
    step_started: Instant,
    started: Instant,
    want_shot: bool,
    shot_taken: bool,
    log: Vec<String>,
}

impl Smoke {
    fn note(&mut self, s: impl Into<String>) {
        let line = format!("[{:6.1}s] {}", self.started.elapsed().as_secs_f32(), s.into());
        self.log.push(line);
    }

    fn write_log(&self) {
        if let Ok(mut f) = std::fs::File::create(self.out.join("smoke.log")) {
            for l in &self.log {
                let _ = writeln!(f, "{l}");
            }
        }
    }
}

impl App {
    pub fn start_smoke(&mut self, pdf: PathBuf, out: PathBuf) {
        let _ = std::fs::create_dir_all(&out);
        let pdf = std::fs::canonicalize(&pdf).unwrap_or(pdf);
        // canonicalize gives a \\?\ path on Windows; PDFium wants a plain one.
        let pdf = PathBuf::from(pdf.to_string_lossy().trim_start_matches(r"\\?\").to_string());
        let mut sm = Smoke {
            pdf: pdf.clone(),
            out,
            step: 0,
            idle_since: None,
            step_started: Instant::now(),
            started: Instant::now(),
            want_shot: false,
            shot_taken: false,
            log: Vec::new(),
        };
        sm.note(format!("Red-Beam {} smoke test, GPU: {}, engine: {}", crate::update::build_label(), self.gfx.adapter_name, self.worker.engine.name()));
        self.smoke = Some(sm);
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_SMOKE, 250, None);
        }
        self.settings.panel_open = false;
        self.open(pdf);
    }

    /// In smoke mode, dialogs and menus would block: log and drop them.
    pub fn smoke_absorb(&mut self) -> bool {
        if self.smoke.is_none() {
            return false;
        }
        let mut notes = Vec::new();
        if let Some(e) = self.pending_error.take() {
            notes.push(format!("ERROR dialog: {e}"));
        }
        if let Some(i) = self.pending_info.take() {
            notes.push(format!("info dialog: {i}"));
        }
        if let Some(k) = self.pending_menu.take() {
            notes.push(format!("menu skipped: {k:?}"));
        }
        self.pending_update_prompt = None;
        self.pending_export = None;
        self.pending_pdf_save = None;
        self.pending_sheet_pick = None;
        self.pending_project_dialog = None;
        self.pending_sheet_save = None;
        self.pending_print = false;
        if let Some(sm) = self.smoke.as_mut() {
            for n in notes {
                sm.note(n);
            }
        }
        true
    }

    pub(super) fn smoke_tick(&mut self) {
        let busy = self.opening.is_some()
            || self.cmp.as_ref().is_some_and(|c| c.opening.is_some())
            || self.worker.busy() > 0
            || self.anim.is_some()
            || self.import_pending > 0
            || self.auto_busy > 0
            || self.pending_auto.is_some()
            || self.project_busy();
        let Some(sm) = self.smoke.as_mut() else { return };
        if sm.started.elapsed() > Duration::from_secs(240) {
            sm.note(format!("FAIL: timed out at step {}", STEPS.get(sm.step).unwrap_or(&"end")));
            sm.write_log();
            std::process::exit(3);
        }
        if sm.shot_taken {
            sm.shot_taken = false;
            sm.step += 1;
            sm.idle_since = None;
            sm.step_started = Instant::now();
            if sm.step >= STEPS.len() {
                let errors = sm.log.iter().filter(|l| l.contains("ERROR") || l.contains("FAIL")).count();
                sm.note(if errors == 0 { "PASS".to_string() } else { format!("FAIL: {errors} error(s)") });
                sm.write_log();
                if errors > 0 {
                    std::process::exit(4);
                }
                unsafe { PostQuitMessage(0) };
                return;
            }
            let step = sm.step;
            sm.note(format!("step {}", STEPS[step]));
            self.smoke_action(step);
            self.invalidate();
            return;
        }
        if busy {
            sm.idle_since = None;
        } else if sm.idle_since.is_none() {
            sm.idle_since = Some(Instant::now());
        }
        let settled = sm.idle_since.is_some_and(|t| t.elapsed() > Duration::from_millis(1500));
        let slow = sm.step_started.elapsed() > Duration::from_secs(30);
        if (settled || slow) && !sm.want_shot {
            if slow && !settled {
                sm.note(format!("slow: step {} did not settle in 30 s, capturing anyway", STEPS[sm.step]));
            }
            sm.want_shot = true;
            self.invalidate();
        }
    }

    /// Between EndDraw and Present: save the frame if a screenshot is due.
    pub(super) fn smoke_capture(&mut self) {
        let Some(sm) = self.smoke.as_ref() else { return };
        if !sm.want_shot {
            return;
        }
        let step = STEPS[sm.step];
        if step == "28-project-register" {
            self.smoke_project_report();
        }
        if step == "30-cloud-check" {
            let flagged = self.cur_changes().map(|l| l.iter().filter(|c| c.clouded == Some(false)).count());
            let sheet = self.doc.as_ref().map(|d| format!("{} sheet {}", d.name, d.current + 1)).unwrap_or_default();
            if let Some(sm) = self.smoke.as_mut() {
                sm.note(format!("cloud check view: {sheet}, changes marked NOT CLOUDED: {flagged:?}"));
                if flagged != Some(1) {
                    sm.note("ERROR: M-301's change should be marked NOT CLOUDED");
                }
            }
        }
        if step == "32-history-first" {
            let sheet = self.doc.as_ref().map(|d| format!("{} sheet {}", d.name, d.current + 1)).unwrap_or_default();
            let ix = self.history.as_ref().map(|h| h.ix);
            let cmp = self.cmp.is_some();
            if let Some(sm) = self.smoke.as_mut() {
                sm.note(format!("history step back: {sheet}, version {ix:?}, comparing {cmp}"));
                if ix != Some(0) || !sheet.contains("rev1") || cmp {
                    sm.note("ERROR: stepping back should show the DD version on its own");
                }
            }
        }
        if step == "34-comment-tracking" {
            let sel = self.selected_markup.and_then(|id| self.takeoff.markups.iter().find(|m| m.id == id)).map(|m| (m.text.clone(), m.refno.clone(), m.due.clone()));
            let sheet = self.doc.as_ref().map(|d| format!("{} sheet {}", d.name, d.current + 1)).unwrap_or_default();
            if let Some(sm) = self.smoke.as_mut() {
                sm.note(format!("search result opened: {sheet}, selected {sel:?}"));
                if !sel.as_ref().is_some_and(|s| s.1.as_deref() == Some("RFI-012")) {
                    sm.note("ERROR: the search result did not open its comment");
                }
            }
        }
        if step == "35-delta-sheets" || step == "36-assign-sheet" {
            let d = self.project.as_ref().and_then(|p| p.data.issues.iter().find(|i| i.kind == crate::project::IssueKind::Delta)).cloned();
            let note = match &d {
                Some(i) => format!(
                    "{step}: {} [{}], pages: {}; unnumbered {}, duplicates {:?}",
                    i.name,
                    i.short_kind(),
                    i.sheets.iter().map(|s| format!("{}={}{}", s.file.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default(), s.number.clone().unwrap_or("?".into()), if s.manual { " (by hand)" } else { "" })).collect::<Vec<_>>().join(", "),
                    i.unnumbered(),
                    i.duplicates()
                ),
                None => "ERROR: the delta was not added".into(),
            };
            let ok = d.as_ref().is_some_and(|i| {
                let num = |f: &str| i.sheets.iter().find(|s| s.file.to_string_lossy().ends_with(f)).and_then(|s| s.number.clone());
                i.number == Some(1)
                    && num("A-101 First Floor Plan.pdf").as_deref() == Some("A-101")
                    && num("A-102.pdf").as_deref() == Some("A-102")
                    && if step == "35-delta-sheets" { i.unnumbered() == 1 } else { num("transmittal.pdf").as_deref() == Some("G-002") && i.unnumbered() == 0 }
            });
            if let Some(sm) = self.smoke.as_mut() {
                sm.note(note);
                if !ok {
                    sm.note(format!("ERROR: {step} is not as expected"));
                }
            }
        }
        if step == "38-log-cell" || step == "38b-log-arrows" {
            let sheet = self.doc.as_ref().map(|d| format!("{} sheet {}", d.name, d.current + 1)).unwrap_or_default();
            let cmp = self.cmp.as_ref().and_then(|c| c.doc.as_ref()).map(|d| d.name.clone());
            let (split, sel) = self.sheet_log.as_ref().map(|v| (v.split, v.sel)).unwrap_or((false, None));
            let left = self.left_inset();
            let status = self.status.clone().unwrap_or_default();
            if let Some(sm) = self.smoke.as_mut() {
                sm.note(format!("{step}: {sheet} over {cmp:?}; log beside it: {split}, selected {sel:?}, drawing starts at x={left:.0}; status: {status}"));
                let ok = if step == "38-log-cell" {
                    sheet.contains("sample-cd") && sheet.ends_with("sheet 4") && cmp.as_deref() == Some("sample-set-rev1.pdf") && split
                } else {
                    // S-201 isn't in Delta 1: its CD version shows on its own.
                    sheet.contains("sample-cd") && sheet.ends_with("sheet 3") && cmp.is_none() && split && status.contains("isn't in")
                };
                if !ok {
                    sm.note(format!("ERROR: {step} did not show the expected sheet beside the log"));
                }
            }
        }
        if step == "40-sheet-edit" {
            let titles: Vec<String> = self
                .project
                .as_ref()
                .map(|p| p.data.issues.iter().filter_map(|i| i.sheets.iter().find(|s| s.number.as_deref() == Some("A-101")).map(|s| format!("{}: {}", i.name, s.title.clone().unwrap_or_default()))).collect())
                .unwrap_or_default();
            let marks = self.sheet_sel.is_some() && self.doc.as_ref().is_some_and(|d| d.name == "sample-cd.pdf" && d.current == 1);
            if let Some(sm) = self.smoke.as_mut() {
                sm.note(format!("A-101 titles by issue: {titles:?}; selected and shown: {marks}"));
                let later_ok = titles.iter().filter(|t| t.starts_with("100% CD") || t.starts_with("Delta 1") || t.starts_with("Issue #006")).all(|t| t.ends_with("Level 1 Floor Plan"));
                let earlier_ok = titles.iter().any(|t| t.starts_with("DD Set") && !t.ends_with("Level 1 Floor Plan"));
                if !later_ok || !earlier_ok || !marks {
                    sm.note("ERROR: the renamed sheet name should carry to later versions only");
                }
            }
        }
        if step == "29-report-jump" {
            let (shift, ix, n) = (self.cmp_shift(), self.cmp.as_ref().and_then(|c| c.change_ix), self.cur_changes().map(|c| c.len()));
            let sheet = self.doc.as_ref().map(|d| format!("{} sheet {}", d.name, d.current + 1)).unwrap_or_default();
            let note = format!("report jump: {sheet}, change {ix:?} of {n:?}, old sheet shifted {:.0},{:.0}", shift.0, shift.1);
            let ok = ix == Some(0) && n.is_some_and(|n| n > 0);
            if let Some(sm) = self.smoke.as_mut() {
                sm.note(note);
                if !ok {
                    sm.note("ERROR: the report click did not open the change");
                }
            }
        }
        let Some(sm) = self.smoke.as_ref() else { return };
        let path = sm.out.join(format!("{}.png", STEPS[sm.step]));
        let result = self.gfx.capture().map(|(w, h, rgba)| {
            let png = crate::png::encode_rgba(w, h, &rgba);
            std::fs::write(&path, png).map(|_| (w, h))
        });
        let paint_ms = self.paint_ms;
        let status = self.status.clone().unwrap_or_default();
        let Some(sm) = self.smoke.as_mut() else { return };
        match result {
            Ok(Ok((w, h))) => sm.note(format!("saved {} ({w}x{h}, paint {paint_ms:.1} ms) status: {status}", path.display())),
            Ok(Err(e)) => sm.note(format!("ERROR writing {}: {e}", path.display())),
            Err(e) => sm.note(format!("ERROR capturing the frame: {e}")),
        }
        sm.want_shot = false;
        sm.shot_taken = true;
    }

    fn smoke_action(&mut self, step: usize) {
        match STEPS[step] {
            "02-pages-list" => {
                self.settings.panel_open = true;
                self.settings.panel_tab = PanelTab::Pages;
                self.settings.pages_list = true;
                self.apply_fit(self.fit);
                self.update_jobs(true);
            }
            "03-thumbs-discipline" => {
                self.settings.pages_list = false;
                let groups = self.disc_groups();
                let note = format!("disciplines found: {:?}", groups.iter().map(|g| (g.0, g.2)).collect::<Vec<_>>());
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(note);
                }
                if let Some(g) = groups.get(1).or(groups.first()) {
                    self.jump_discipline(g.1);
                }
            }
            "04-format-bar" => {
                self.markup_mode = true;
                self.set_tool(Tool::Select);
                let Some((pw, ph)) = self.page_size() else { return };
                let (x, y) = (pw * 0.30, ph * 0.30);
                let t = self.smoke_markup(MKind::Text, vec![[x, y], [x + 260.0, y + 70.0]], "VERIFY ALL DIMENSIONS IN FIELD BEFORE FABRICATION");
                let c = self.smoke_markup(MKind::Callout, vec![[x + 40.0, y + 220.0], [x + 320.0, y + 120.0], [x + 560.0, y + 190.0]], "PROVIDE BLOCKING\nSEE DETAIL 5/A-501");
                self.smoke_markup(MKind::Cloud, vec![[x - 40.0, y + 260.0], [x + 300.0, y + 420.0]], "");
                self.set_sel_markup(t);
                if let Some(c) = c {
                    self.toggle_markup_selection(c);
                }
                self.toggle_bold();
            }
            "05-takeoff-quantities" => {
                self.set_sel_markup(None);
                self.markup_mode = false;
                if let Some(p) = self.takeoff_sheet() {
                    self.takeoff.scales.insert(p, Scale::from_ratio("1/8\" = 1'-0\"", 96.0));
                    let Some((pw, ph)) = self.page_size() else { return };
                    let pts = vec![[pw * 0.55, ph * 0.25], [pw * 0.80, ph * 0.25], [pw * 0.80, ph * 0.60], [pw * 0.55, ph * 0.60]];
                    self.takeoff.add(p, Kind::Area, pts, "General", crate::takeoff::DEFAULT_LAYER);
                    self.save_takeoff();
                }
                self.set_tool(Tool::Measure(Kind::Area));
                self.show_qty = true;
            }
            "06-text-prompt" => {
                self.show_qty = false;
                self.set_tool(Tool::Select);
                if let Some(id) = self.takeoff.markups.iter().find(|m| m.kind == MKind::Callout).map(|m| m.id) {
                    self.ask_markup_text(id);
                }
            }
            "07-help" => {
                self.prompt = None;
                self.show_help = true;
            }
            "08-compare-overlay" => {
                self.show_help = false;
                // tests/sample-set-rev1.pdf next to the set, if present.
                let pdf = self.smoke.as_ref().map(|s| s.pdf.clone());
                if let Some(p) = pdf {
                    let rev1 = p.with_file_name(format!("{}-rev1.pdf", p.file_stem().map(|s| s.to_string_lossy()).unwrap_or_default()));
                    self.go_to_page(1);
                    self.start_compare(if rev1.exists() { rev1 } else { p });
                }
            }
            "09-compare-side" => self.set_cmp_mode(super::CmpMode::Side),
            "10-import-bluebeam" => {
                // tests/sample-bluebeam.pdf: annotations written the way
                // Bluebeam writes them; opening it imports them (no prompt
                // in smoke mode).
                let pdf = self.smoke.as_ref().map(|s| s.pdf.with_file_name("sample-bluebeam.pdf"));
                if let Some(p) = pdf.filter(|p| p.exists()) {
                    // Start clean: a sidecar from an earlier run would skip the import.
                    let _ = std::fs::remove_file(crate::takeoff::Takeoff::sidecar_path(&p));
                    self.markup_mode = true;
                    self.open(p);
                } else if let Some(sm) = self.smoke.as_mut() {
                    sm.note("ERROR: tests/sample-bluebeam.pdf not found");
                }
            }
            "11-imported-quantities" => {
                self.markup_mode = false;
                self.show_qty = true;
                let units = self.takeoff.units;
                let lines: Vec<String> = self
                    .takeoff
                    .items
                    .iter()
                    .map(|m| format!("{:?} {} = {} (scale {})", m.kind, m.group, crate::takeoff::fmt_qty(m.qty(self.takeoff.scale_of(m)), units), self.takeoff.scale_of(m).map(|s| s.label.clone()).unwrap_or_default()))
                    .collect();
                let n_markups = self.takeoff.markups.len();
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("imported markups on the sheet: {n_markups}"));
                    for l in lines {
                        sm.note(format!("measure: {l}"));
                    }
                }
            }
            "12-password-prompt" => {
                self.show_qty = false;
                self.smoke_open("sample-locked.pdf");
            }
            "13-password-opened" => {
                let asked = matches!(self.prompt.as_ref().map(|p| &p.purpose), Some(super::tools::PromptFor::Password { .. }));
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(if asked { "password prompt shown".to_string() } else { "ERROR: no password prompt for the locked PDF".to_string() });
                }
                if let Some(p) = self.prompt.as_mut() {
                    p.text = "redbeam".into();
                }
                self.prompt_confirm();
            }
            "14-layers" => {
                let name = self.doc.as_ref().map(|d| d.name.clone()).unwrap_or_default();
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("open after password: {name}"));
                    if !name.contains("locked") {
                        sm.note("ERROR: the locked PDF did not open with its password");
                    }
                }
                self.smoke_open("sample-layers.pdf");
            }
            "15-layer-hidden" => {
                let layers = self.doc.as_ref().map(|d| d.layers.clone()).unwrap_or_default();
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("PDF layers found: {layers:?}"));
                    if layers.is_empty() {
                        sm.note("ERROR: no PDF layers found in sample-layers.pdf");
                    }
                }
                self.takeoff.hidden_layers = vec!["M-DUCT".into()];
                self.save_takeoff();
                self.refresh_annot_visibility();
            }
            "16-ocr-scanned" => {
                self.takeoff.hidden_layers.clear();
                self.save_takeoff();
                self.smoke_open("sample-scanned.pdf");
            }
            "17-ocr-find" => {
                self.run_find("CORRIDOR".into());
                let hits = self.find.as_ref().map(|f| f.hits.len()).unwrap_or(0);
                let ocr = self.doc.as_ref().map(|d| d.ocr_pages).unwrap_or(0);
                let words = self.doc.as_ref().and_then(|d| self.texts.get(&(d.id, 0))).map(|w| w.iter().map(|x| x.text.clone()).collect::<Vec<_>>().join(" ")).unwrap_or_default();
                let available = crate::ocr::available();
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("OCR available: {available}, sheets read by OCR: {ocr}, hits for CORRIDOR: {hits}"));
                    sm.note(format!("OCR text: {words}"));
                    if available && hits == 0 {
                        sm.note("ERROR: OCR found no CORRIDOR on the scanned sheet");
                    }
                }
            }
            "18-auto-area" => {
                // Back to the sample set (its tab), sheet A-101, unit 101.
                let set = self.smoke.as_ref().map(|s| s.pdf.clone());
                if let Some(p) = set {
                    self.open(p);
                }
                if self.cmp.is_some() {
                    self.end_compare();
                }
                self.go_to_page(1);
                if let Some(p) = self.takeoff_sheet() {
                    self.takeoff.scales.insert(p, Scale::from_ratio("1/8\" = 1'-0\"", 96.0));
                }
                self.markup_mode = false;
                self.show_qty = false;
                self.set_tool(Tool::AutoArea);
                // Unit 101: centre of the first bay (PDF points 388, 634).
                self.auto_fill_at([388.0 * 4.0 / 3.0, (1728.0 - 634.0) * 4.0 / 3.0]);
            }
            "19-auto-count" => {
                self.go_to_page(2);
                if let Some(p) = self.takeoff_sheet() {
                    self.takeoff.scales.insert(p, Scale::from_ratio("1/8\" = 1'-0\"", 96.0));
                }
                self.set_tool(Tool::AutoCount);
                // One column square on S-201 (grid B-2).
                self.auto_count_box([733.0, 1442.0, 779.0, 1488.0]);
            }
            "20-auto-results" => {
                let units = self.takeoff.units;
                let mut lines = Vec::new();
                for m in self.takeoff.items.iter().filter(|m| m.kind == Kind::Count || (m.kind == Kind::Area && m.sheet == 1)) {
                    lines.push(format!(
                        "sheet {} {:?}: {} ({} points, {} cut-outs)",
                        m.sheet + 1,
                        m.kind,
                        crate::takeoff::fmt_qty(m.qty(self.takeoff.scale_of(m)), units),
                        m.points.len(),
                        m.holes.len()
                    ));
                }
                let status = self.status.clone().unwrap_or_default();
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("status: {status}"));
                    if !lines.iter().any(|l| l.contains("Area")) {
                        sm.note("ERROR: auto area made no area");
                    }
                    if !lines.iter().any(|l| l.contains("Count: 24")) {
                        sm.note("ERROR: auto count did not find the 24 columns");
                    }
                    for l in lines {
                        sm.note(format!("auto: {l}"));
                    }
                }
            }
            "21-new-measures" => {
                // A circle, an angle, a perimeter with an arc side, and a
                // rectangle, drawn as a user would (clicks), on S-201.
                self.show_qty = true;
                let sheet = self.takeoff_sheet().unwrap_or(0);
                let (group, layer) = (self.group.clone(), self.layer.clone());
                self.takeoff.add(sheet, Kind::Circle, vec![[1200.0, 900.0], [1248.0, 900.0]], &group, &layer);
                self.takeoff.add(sheet, Kind::Angle, vec![[1400.0, 1000.0], [1300.0, 1000.0], [1300.0, 900.0]], &group, &layer);
                let mut per = vec![[1500.0, 1100.0], [1700.0, 1100.0]];
                per.extend(crate::takeoff::arc_points([1700.0, 1100.0], [1750.0, 1150.0], [1700.0, 1200.0], 6.0));
                per.push([1500.0, 1200.0]);
                self.takeoff.add(sheet, Kind::Perimeter, per, &group, &layer);
                self.set_tool(Tool::RectArea);
                for p in [[1000.0f32, 1150.0f32], [1192.0, 1246.0]] {
                    let sp = self.to_screen(p);
                    self.tools_canvas_down(sp[0], sp[1]);
                }
                self.save_takeoff();
            }
            "22-measure-results" => {
                let units = self.takeoff.units;
                let sheet = self.takeoff_sheet().unwrap_or(0);
                let lines: Vec<String> = self
                    .takeoff
                    .items
                    .iter()
                    .filter(|m| m.sheet == sheet && m.kind != Kind::Count)
                    .map(|m| format!("{:?}: {}", m.kind, crate::takeoff::fmt_qty(m.qty(self.takeoff.scale_of(m)), units)))
                    .collect();
                if let Some(sm) = self.smoke.as_mut() {
                    for want in ["Circle", "Angle", "Perimeter", "Area"] {
                        if !lines.iter().any(|l| l.starts_with(want)) {
                            sm.note(format!("ERROR: no {want} measurement"));
                        }
                    }
                    for l in lines {
                        sm.note(format!("measure: {l}"));
                    }
                }
            }
            "23-custom-columns" => {
                // Typed the way a user would: the columns prompt, then the
                // group's inputs prompt.
                self.set_tool(Tool::Select);
                self.prompt = Some(super::tools::Prompt {
                    title: String::new(),
                    hint: String::new(),
                    text: "SF with waste = SF * (1 + waste/100)\nLabour hours = ROUNDUP(SF * hours_per_sf, 1)\nColumns per EA = EA".into(),
                    purpose: super::tools::PromptFor::Columns,
                });
                self.prompt_confirm();
                if let Some(i) = self.takeoff.groups.iter().position(|g| g.name == self.group) {
                    self.prompt = Some(super::tools::Prompt {
                        title: String::new(),
                        hint: String::new(),
                        text: "waste = 10, hours_per_sf = 0.02".into(),
                        purpose: super::tools::PromptFor::GroupInputs(i),
                    });
                    self.prompt_confirm();
                }
                let lines: Vec<String> = self
                    .takeoff
                    .group_totals()
                    .iter()
                    .flat_map(|(g, t)| self.takeoff.column_values(g, t).into_iter().map(move |(n, v)| format!("{}: {n} = {v:?}", g.name)))
                    .collect();
                if let Some(sm) = self.smoke.as_mut() {
                    if lines.iter().any(|l| l.contains("Err")) {
                        sm.note("ERROR: a custom column could not be evaluated");
                    }
                    for l in lines {
                        sm.note(format!("column: {l}"));
                    }
                }
                self.show_qty = true;
            }
            "24-excel-link" => {
                // A small estimate template with a named cell and a formula,
                // linked and updated the way a user would from Export.
                let Some(out) = self.smoke.as_ref().map(|s| s.out.clone()) else { return };
                let path = out.join("estimate.xlsx");
                let made = (|| -> Result<(), rust_xlsxwriter::XlsxError> {
                    let mut wb = rust_xlsxwriter::Workbook::new();
                    let ws = wb.add_worksheet();
                    ws.set_name("Estimate")?;
                    ws.write_string(0, 0, "Area SF")?;
                    ws.write_number(0, 1, 0.0)?;
                    ws.write_formula(1, 1, rust_xlsxwriter::Formula::new("=B1*3.25"))?;
                    wb.define_name("RB_General_SF", "=Estimate!$B$1")?;
                    wb.save(&path)
                })();
                if let Err(e) = made {
                    if let Some(sm) = self.smoke.as_mut() {
                        sm.note(format!("ERROR: could not make the test workbook: {e}"));
                    }
                    return;
                }
                self.link_workbook(path);
            }
            "25-markups-list" => {
                // Markups tab: a reply and a checkmark on the callout,
                // filtered to callouts, then the three report formats.
                self.show_qty = false;
                self.settings.panel_open = true;
                self.settings.panel_tab = PanelTab::Markups;
                self.apply_fit(self.fit);
                let Some((id, sheet)) = self.takeoff.markups.iter().find(|m| m.kind == MKind::Callout).map(|m| (m.id, m.sheet)) else {
                    if let Some(sm) = self.smoke.as_mut() {
                        sm.note("ERROR: no callout to reply to");
                    }
                    return;
                };
                self.go_to_markup(id, sheet);
                self.add_reply(id, "Blocking added per ASI-3.".into());
                if let Some(m) = self.takeoff.markups.iter_mut().find(|m| m.id == id) {
                    m.checked = true;
                }
                self.markup_filter.kind = Some(MKind::Callout);
                let shown = self.filtered_markups().len();
                let Some(out) = self.smoke.as_ref().map(|s| s.out.clone()) else { return };
                for (kind, file) in [
                    (super::tools::ExportKind::MarkupsPdf, "markups.pdf"),
                    (super::tools::ExportKind::MarkupsExcel, "markups.xlsx"),
                    (super::tools::ExportKind::MarkupsCsv, "markups.csv"),
                ] {
                    self.export_markup_report(kind, out.join(file));
                }
                let csv = std::fs::read_to_string(out.join("markups.csv")).unwrap_or_default();
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("callouts shown: {shown}; report: {}", csv.replace('\n', " / ")));
                    if !csv.contains("ASI-3") {
                        sm.note("ERROR: the reply is missing from the markups report");
                    }
                }
            }
            "26-markup-extras" => {
                // Polygon, polyline, dimension, symbols, a legend and a link
                // on S-201, with the Markups list closed.
                self.markup_filter = Default::default();
                self.settings.panel_open = false;
                self.go_to_page(2);
                self.markup_mode = true;
                self.apply_fit(super::FitMode::Page);
                let click = |app: &mut App, p: [f32; 2]| {
                    let sp = app.to_screen(p);
                    app.tools_canvas_down(sp[0], sp[1]);
                };
                self.set_tool(Tool::Markup(MKind::Polygon));
                for p in [[900.0, 400.0], [1100.0, 380.0], [1150.0, 560.0], [950.0, 600.0]] {
                    click(self, p);
                }
                self.finish_measure();
                self.set_tool(Tool::Markup(MKind::Polyline));
                for p in [[1300.0, 400.0], [1400.0, 500.0], [1500.0, 420.0], [1600.0, 520.0]] {
                    click(self, p);
                }
                self.finish_measure();
                let dim_text = self.dimension_text([700.0, 1650.0], [1180.0, 1650.0]);
                self.add_markup(MKind::Dimension, vec![[700.0, 1650.0], [1180.0, 1650.0]], dim_text);
                for (i, name) in ["Revision|4", "Check", "Cross", "North", "Question", "Hold"].iter().enumerate() {
                    self.place_symbol([800.0 + i as f32 * 120.0, 800.0], name.to_string());
                }
                let legend = self.add_markup(MKind::Legend, vec![[1700.0, 900.0], [2000.0, 1260.0]], String::new());
                if let Some(id) = legend {
                    self.set_link(id, "A-101".into());
                }
                let kinds: Vec<String> = self.takeoff.markups.iter().filter(|m| m.sheet == 2).map(|m| m.summary()).collect();
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("markups on S-201: {kinds:?}"));
                    for want in ["Polygon", "Polyline", "Dimension", "Symbol", "Legend"] {
                        if !kinds.iter().any(|k| k.starts_with(want)) {
                            sm.note(format!("ERROR: no {want} markup"));
                        }
                    }
                }
                self.set_tool(Tool::Select);
            }
            "27-snapshot-presets" => {
                // Snapshot of the legend area to the clipboard, and presets
                // exported and imported again.
                let b = [1700.0f32, 900.0, 2000.0, 1260.0];
                self.set_tool(Tool::Snapshot);
                self.snapshot_box(b);
                let Some(out) = self.smoke.as_ref().map(|s| s.out.clone()) else { return };
                self.settings.presets = vec![crate::settings::Preset {
                    name: "6in slab".into(),
                    tool: crate::settings::PresetTool::Volume,
                    group: "Concrete".into(),
                    layer: crate::takeoff::DEFAULT_LAYER.into(),
                    ends: Default::default(),
                    leader: Default::default(),
                    depth_in: Some(6.0),
                    height_in: None,
                    slope: None,
                    color: 0,
                    width: 2.0,
                    font: 14.0,
                    bold: false,
                    italic: false,
                    text_color: None,
                    fill: None,
                }];
                self.export_presets(out.join("presets.json"));
                self.settings.presets.clear();
                self.import_presets(out.join("presets.json"));
                let n = self.settings.presets.len();
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("presets after export + import: {n}"));
                    if n != 1 {
                        sm.note("ERROR: presets did not round-trip");
                    }
                }
            }
            "28-project-register" => {
                // A project with three issues: the DD set (sample-set-rev1),
                // Bulletin 1 (one sheet renamed, one new) and the CD set.
                let Some((pdf, out)) = self.smoke.as_ref().map(|s| (s.pdf.clone(), s.out.clone())) else { return };
                let folder = out.join("project");
                let _ = std::fs::remove_dir_all(&folder);
                let _ = std::fs::create_dir_all(&folder);
                // The job folder holds its own copies of the drawings.
                for f in ["sample-set-rev1.pdf", "sample-bulletin.pdf", "sample-cd.pdf"] {
                    let _ = std::fs::copy(pdf.with_file_name(f), folder.join(f));
                }
                // A takeoff and a markup on the DD set, to carry forward.
                let dd = serde_json::json!({
                    "version": 2, "units": "FeetInches", "next_id": 10,
                    "scales": {"1": {"real_in_per_dip": 1.0, "label": "1/8\" = 1'-0\""}, "2": {"real_in_per_dip": 1.0, "label": "1/8\" = 1'-0\""}, "3": {"real_in_per_dip": 1.0, "label": "1/8\" = 1'-0\""}},
                    "groups": [{"name": "General", "color": 14035500}],
                    "items": [
                        {"id": 1, "sheet": 2, "kind": "Area", "group": "General", "points": [[650.0, 1990.0], [1120.0, 1990.0], [1120.0, 2080.0], [650.0, 2080.0]]},
                        {"id": 2, "sheet": 2, "kind": "Length", "group": "General", "points": [[300.0, 700.0], [900.0, 700.0]]},
                        {"id": 3, "sheet": 1, "kind": "Length", "group": "General", "points": [[500.0, 600.0], [1200.0, 600.0]]}
                    ],
                    "markups": [
                        {"id": 4, "sheet": 3, "kind": "Cloud", "points": [[2160.0, 1320.0], [2290.0, 1470.0]], "color": 14035500, "width": 2.0, "font": 14.0}
                    ]
                });
                match serde_json::from_value::<crate::takeoff::Takeoff>(dd) {
                    Ok(t) => {
                        let _ = t.save(&crate::takeoff::Takeoff::sidecar_path(&folder.join("sample-set-rev1.pdf")));
                    }
                    Err(e) => {
                        if let Some(sm) = self.smoke.as_mut() {
                            sm.note(format!("ERROR: test takeoff: {e}"));
                        }
                    }
                }
                self.create_project(folder.clone(), "Sample Project".into());
                let issues = [
                    ("DD Set", "2026-06-01", "sample-set-rev1.pdf"),
                    ("Bulletin 1", "2026-07-15", "sample-bulletin.pdf"),
                    ("100% CD", "2026-09-01", "sample-cd.pdf"),
                ];
                for (name, date, file) in issues {
                    let f = folder.join(file);
                    if !f.exists() {
                        if let Some(sm) = self.smoke.as_mut() {
                            sm.note(format!("ERROR: {} is missing", f.display()));
                        }
                        continue;
                    }
                    self.add_issue_now(name.into(), date.into(), crate::project::guess_phase(name), crate::project::IssueKind::Set, vec![f]);
                }
                // Show the CD set's register and report (all are logged).
                let cd = self.project.as_ref().and_then(|p| p.data.issues.last()).map(|i| i.id);
                if let Some(p) = self.project.as_mut() {
                    p.expanded = cd;
                }
            }
            "30-cloud-check" => {
                // M-301's change was left unclouded: open it from the report.
                let target = self.project.as_ref().and_then(|p| {
                    let iss = p.data.issues.last()?;
                    let n = iss.report.as_ref()?.changed().position(|d| d.new.number.as_deref() == Some("M-301"))?;
                    Some((iss.id, n))
                });
                match target {
                    Some((id, n)) => self.open_report_change(id, n, 0),
                    None => {
                        if let Some(sm) = self.smoke.as_mut() {
                            sm.note("ERROR: M-301 is not in the CD report");
                        }
                    }
                }
            }
            "31-sheet-history" => {
                // M-301 is on screen (from the cloud check): its timeline.
                self.open_history();
                let note = match &self.history {
                    Some(h) => format!("history of {}: {} at {}", h.number, h.versions.iter().map(|v| format!("{} ({:?} changes)", v.name, v.changes)).collect::<Vec<_>>().join(", "), h.ix),
                    None => "ERROR: no sheet history opened".into(),
                };
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(note);
                }
            }
            "32-history-first" => {
                // Scrub back to the first version.
                self.history_step(-1);
            }
            "33-cost-of-change" => {
                // Price the walls ($10/LF) in every issue's takeoff and add a
                // 50' wall to the CD set's S-201: +50 LF, +$500 since Bulletin 1.
                let Some(p) = &self.project else { return };
                let folder = p.folder();
                let cd = p.data.issues.last().map(|i| i.id);
                self.settings.units_default = crate::takeoff::Units::DecimalFeet;
                for f in ["sample-set-rev1.pdf", "sample-bulletin.pdf", "sample-cd.pdf"] {
                    let path = folder.join(f);
                    let extra = f == "sample-cd.pdf";
                    self.with_takeoff(&path, |t| {
                        let g = t.ensure_group("General");
                        if let Some(g) = t.groups.iter_mut().find(|x| x.name == g) {
                            g.prices.per_lf = Some(10.0);
                        }
                        if extra {
                            t.next_id += 1;
                            let id = t.next_id;
                            if let Some(mut m) = t.items.iter().find(|m| m.sheet == 2 && m.kind == crate::takeoff::Kind::Length).cloned() {
                                m.id = id;
                                m.source = None;
                                m.points = vec![[300.0, 900.0], [900.0, 900.0]];
                                t.items.push(m);
                            }
                        }
                        ((), true)
                    });
                }
                if let Some(p) = self.project.as_mut() {
                    p.expanded = cd;
                }
                self.settings.panel_tab = PanelTab::Project;
                let rows = cd.and_then(|id| self.cost_of_change(id)).unwrap_or_default();
                let lines: Vec<String> = rows.iter().map(|g| format!("{}: {} {}", g.group, g.describe(crate::takeoff::Units::DecimalFeet), crate::costdiff::fmt_delta_money(g.d_cost()))).collect();
                let ok = rows.iter().any(|g| g.group == "General" && (g.d_len() - 600.0).abs() < 1.0 && (g.d_cost() - 500.0).abs() < 0.01 && g.d_area().abs() < 1.0);
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("cost of change CD since Bulletin 1: {}", lines.join("; ")));
                    if !ok {
                        sm.note("ERROR: the cost of change is not +50 LF / +$500");
                    }
                }
                if let Some(id) = cd {
                    let out = folder.join("cost of change.xlsx");
                    self.export_cost_of_change(id, out.clone());
                    let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
                    if let Some(sm) = self.smoke.as_mut() {
                        sm.note(format!("cost of change workbook: {size} bytes"));
                        if size < 1000 {
                            sm.note("ERROR: the cost of change workbook was not written");
                        }
                    }
                }
            }
            "34-comment-tracking" => {
                // Track the comment carried onto the CD set's M-301 (its drawing
                // changed, so it may be addressed), find it by its RFI number
                // across the project and open it.
                self.history = None;
                let Some(folder) = self.project.as_ref().map(|p| p.folder()) else { return };
                self.with_takeoff(&folder.join("sample-cd.pdf"), |t| {
                    if let Some(m) = t.markups.iter_mut().find(|m| m.sheet == 3) {
                        m.text = "Confirm duct size".into();
                        m.refno = Some("RFI-012".into());
                        m.due = Some("2026-10-01".into());
                        m.status = crate::markup::Status::Open;
                    }
                    ((), true)
                });
                let stats = self.comment_stats();
                self.project_search("rfi-012".into());
                let hits: Vec<String> = self.project.as_ref().and_then(|p| p.search.as_ref()).map(|(_, v)| v.iter().map(|h| format!("{} / {} / {} / {}", h.issue, h.sheet, h.text, h.detail)).collect()).unwrap_or_default();
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("comments (open, overdue, may be addressed): {stats:?}; search rfi-012: {hits:?}"));
                    if stats != Some((1, 1, 1)) || hits.is_empty() {
                        sm.note("ERROR: comment tracking is not as expected");
                    }
                }
                let first = self.project.as_ref().and_then(|p| p.search.as_ref()).and_then(|(_, v)| v.first().cloned());
                if let Some(h) = first {
                    self.open_hit(&h);
                }
            }
            "35-delta-sheets" => {
                // A delta sent as separate one-sheet PDFs, with a transmittal.
                let Some((pdf, folder)) = self.smoke.as_ref().map(|s| s.pdf.clone()).zip(self.project.as_ref().map(|p| p.folder())) else { return };
                let src = pdf.with_file_name("sample-delta");
                let dst = folder.join("Delta 1");
                let _ = std::fs::create_dir_all(&dst);
                let mut files = Vec::new();
                for f in ["A-101 First Floor Plan.pdf", "A-102.pdf", "transmittal.pdf"] {
                    if std::fs::copy(src.join(f), dst.join(f)).is_ok() {
                        files.push(dst.join(f));
                    }
                }
                let id = self.add_issue_now("Delta 1 \u{2013} HUD Responses".into(), "2026-10-01".into(), crate::project::Phase::Other, crate::project::IssueKind::Delta, files);
                if let Some(p) = self.project.as_mut() {
                    p.expanded = id;
                    p.sheet_list = id;
                }
            }
            "36-assign-sheet" => {
                // Number the transmittal by hand, then read the PDFs again:
                // the hand-set number must survive.
                let Some((id, k)) = self.project.as_ref().and_then(|p| {
                    let iss = p.data.issues.iter().find(|i| i.kind == crate::project::IssueKind::Delta)?;
                    Some((iss.id, iss.sheets.iter().position(|s| s.number.is_none())?))
                }) else {
                    if let Some(sm) = self.smoke.as_mut() {
                        sm.note("ERROR: no unnumbered page in the delta");
                    }
                    return;
                };
                if !self.assign_sheet(id, k, "G-002 Transmittal") {
                    if let Some(sm) = self.smoke.as_mut() {
                        sm.note("ERROR: assigning a sheet number was refused");
                    }
                }
                self.read_issue_sheets(id);
            }
            "37-sheet-log" => {
                self.settings.panel_open = false;
                self.apply_fit(self.fit);
                self.toggle_sheet_log();
                let Some(p) = &self.project else { return };
                let log = crate::sheetlog::build(&p.data);
                let rows: Vec<String> = log.rows.iter().map(|r| format!("{}: {}", r.number, r.cells.iter().map(|c| { let t = c.text(); if t.is_empty() { "-".to_string() } else { t } }).collect::<Vec<_>>().join(" | "))).collect();
                let cell = |n: &str, k: usize| log.rows.iter().find(|r| r.number == n).and_then(|r| r.cells.get(k).cloned());
                // Columns: DD, Bulletin 1, 100% CD, Delta 1.
                let ok = log.issues.len() == 4
                    && cell("A-102", 1) == Some(crate::sheetlog::Cell::New)
                    && cell("A-102", 2) == Some(crate::sheetlog::Cell::Removed)
                    && matches!(cell("M-301", 2), Some(crate::sheetlog::Cell::Changed { unclouded: 1, .. }))
                    && matches!(cell("S-201", 2), Some(crate::sheetlog::Cell::Changed { ref deltas, .. }) if deltas == &vec!["2".to_string()])
                    && cell("G-002", 3) == Some(crate::sheetlog::Cell::New);
                let out = p.folder().join("sheet log.xlsx");
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("sheet log: {} sheets x {} issues", log.rows.len(), log.issues.len()));
                    for r in rows {
                        sm.note(format!("  {r}"));
                    }
                    if !ok {
                        sm.note("ERROR: the sheet log is not as expected");
                    }
                }
                self.export_sheet_log(out.clone());
                let size = std::fs::metadata(&out).map(|m| m.len()).unwrap_or(0);
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("sheet log workbook: {size} bytes"));
                    if size < 1000 {
                        sm.note("ERROR: the sheet log workbook was not written");
                    }
                }
            }
            "38-log-cell" => {
                // Click M-301 in the 100% CD column: it opens beside the log,
                // over the DD version.
                let Some((row, col)) = self.project.as_ref().map(|p| crate::sheetlog::build(&p.data)).and_then(|log| Some((log.rows.iter().position(|r| r.number == "M-301")?, 2))) else { return };
                self.select_log_cell(row, col, false);
            }
            "38b-log-arrows" => {
                // Up from M-301: the sheet above it in the log (A-102, as
                // Structural comes before Architectural in the NCS order),
                // removed by the CD set. Right: Delta 1, which re-adds A-102.
                // Up twice: A-101 (in Delta 1), then S-201, which Delta 1
                // doesn't include, so its version in force (the CD set's)
                // shows on its own.
                self.sheet_log_nav(-1, 0);
                self.sheet_log_nav(0, 1);
                let a102 = (self.doc.as_ref().map(|d| d.name.clone()), self.status.clone());
                self.sheet_log_nav(-1, 0);
                let a101 = (self.doc.as_ref().map(|d| d.name.clone()), self.status.clone());
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("A-102 in Delta 1: {a102:?}; A-101 in Delta 1: {a101:?}"));
                    if a102.1.as_deref().is_some_and(|s| s.contains("removed")) {
                        sm.note("ERROR: A-102 is back in Delta 1, not removed");
                    }
                }
                self.sheet_log_nav(-1, 0);
            }
            "39-issue-folder" => {
                // A new issue arrives as a subfolder named by the convention.
                self.sheet_log = None;
                let Some((pdf, folder)) = self.smoke.as_ref().map(|s| s.pdf.clone()).zip(self.project.as_ref().map(|p| p.folder())) else { return };
                let dst = folder.join("Issue #006 - CD - 100 - 261101 (Delta - 02)");
                let _ = std::fs::create_dir_all(&dst);
                for f in ["A-101 First Floor Plan.pdf", "A-102.pdf"] {
                    let _ = std::fs::copy(pdf.with_file_name("sample-delta").join(f), dst.join(f));
                }
                self.scan_issue_folders();
                let found: Vec<String> = self.project.as_ref().map(|p| p.found.iter().map(|f| format!("{} -> {:?}", f.name, f.parsed)).collect()).unwrap_or_default();
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("new issue folders: {found:?}"));
                    if found.len() != 1 {
                        sm.note("ERROR: expected exactly one new issue folder (Delta 1's folder is already an issue)");
                    }
                }
                self.add_found(0);
                let added = self.project.as_ref().and_then(|p| p.data.issues.iter().find(|i| i.seq == Some(6))).map(|i| (i.kind, i.number, i.percent, i.date.clone(), i.phase, i.folder.clone()));
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("added from the folder: {added:?}"));
                    if !added.as_ref().is_some_and(|a| a.0 == crate::project::IssueKind::Delta && a.1 == Some(2) && a.2 == Some(100) && a.3 == "2026-11-01" && a.4 == crate::project::Phase::CD) {
                        sm.note("ERROR: the issue folder's name was not read as Issue #6, CD 100%, Delta 2, 2026-11-01");
                    }
                }
            }
            "40-sheet-edit" => {
                // Select A-101 in the CD set: its page opens with the number
                // highlighted. Rename it there; later versions follow.
                let Some((cd, k)) = self.project.as_ref().and_then(|p| {
                    let iss = p.data.issues.iter().find(|i| i.name == "100% CD")?;
                    Some((iss.id, iss.sheets.iter().position(|s| s.number.as_deref() == Some("A-101"))?))
                }) else { return };
                self.settings.panel_open = true;
                self.settings.panel_tab = PanelTab::Project;
                if let Some(p) = self.project.as_mut() {
                    p.expanded = Some(cd);
                    p.sheet_list = Some(cd);
                }
                self.select_sheet(cd, k);
                self.start_sheet_edit(1);
                if let Some(e) = self.sheet_edit.as_mut() {
                    e.cells[1] = "Level 1 Floor Plan".into();
                }
                self.commit_sheet_edit();
            }
            "29-report-jump" => {
                // Click the first changed sheet of the CD set's report.
                let cd = self.project.as_ref().and_then(|p| p.data.issues.last()).map(|i| i.id);
                if let Some(id) = cd {
                    self.open_report_change(id, 0, 0);
                }
            }
            _ => {}
        }
    }

    /// Log the project's sheet registers once its sheets are read.
    fn smoke_project_report(&mut self) {
        let Some(p) = &self.project else { return };
        let mut notes = Vec::new();
        for iss in &p.data.issues {
            let reg = p.data.register(iss.id);
            let list: Vec<String> = reg
                .iter()
                .filter(|c| !matches!(c, crate::project::Change::Same(_)))
                .map(|c| match c {
                    crate::project::Change::Added(s) => format!("+{}", s.label()),
                    crate::project::Change::Removed(s) => format!("-{}", s.label()),
                    crate::project::Change::Renamed { old, new } => format!("~{} (was {})", new.label(), old.title.clone().unwrap_or_default()),
                    crate::project::Change::Same(_) => String::new(),
                })
                .collect();
            notes.push(format!("issue {} [{} {}]: {} sheets; {}", iss.name, iss.phase.name(), iss.date, iss.sheets.len(), list.join(", ")));
        }
        for iss in &p.data.issues {
            let Some(r) = &iss.report else { continue };
            let sheets: Vec<String> = r
                .sheets
                .iter()
                .map(|d| format!("{} {} change(s), shift {:.0},{:.0}", d.new.number.clone().unwrap_or_default(), d.changes.len(), d.shift.0, d.shift.1))
                .collect();
            notes.push(format!("report {}: {} of {} sheets changed, {} changes [{}]", iss.name, r.changed().count(), r.sheets.len(), r.change_count(), sheets.join("; ")));
        }
        // The bulletin was plotted 30 pt right and 20 pt lower: its A-101
        // must line up with the CD set's (shift about -40, -26.7 in page
        // units of 1/96 in).
        let aligned = p.data.issues.last().and_then(|i| i.report.as_ref()).and_then(|r| r.sheets.iter().find(|d| d.new.number.as_deref() == Some("A-101"))).map(|d| d.shift);
        if !aligned.is_some_and(|(x, y)| (x + 40.0).abs() < 3.0 && (y + 26.7).abs() < 3.0) {
            notes.push(format!("ERROR: the re-plotted bulletin sheet was not lined up: {aligned:?}"));
        }
        // Cloud check: S-201's change is clouded (delta 2) with one empty
        // cloud; M-301's change isn't clouded; the title block's revision
        // field changes on most sheets and doesn't count.
        if let Some(r) = p.data.issues.last().and_then(|i| i.report.as_ref()) {
            let by = |n: &str| r.sheets.iter().find(|d| d.new.number.as_deref() == Some(n));
            let s201 = by("S-201").map(|d| (d.design_changes().count(), d.changes.iter().filter(|c| c.unclouded()).count(), d.empty_clouds.len(), d.clouds.len(), d.deltas()));
            let m301 = by("M-301").map(|d| d.changes.iter().filter(|c| c.unclouded()).count());
            let tb = r.sheets.iter().flat_map(|d| &d.changes).filter(|c| c.title_block).count();
            notes.push(format!("cloud check: uses clouds {}, not clouded {}, empty clouds {}, title block changes {tb}; S-201 (changes, not clouded, empty, clouds, deltas) {s201:?}; M-301 not clouded {m301:?}", r.uses_clouds(), r.unclouded(), r.empty_clouds()));
            let ok = s201.as_ref().is_some_and(|(k, u, e, c, d)| *k == 1 && *u == 0 && *e == 1 && *c == 2 && d.contains(&"2".to_string())) && m301 == Some(1) && tb >= 3;
            if !ok {
                notes.push("ERROR: the cloud check is not as expected".into());
            }
        }
        // Carry forward: the CD set's takeoff came from the DD set (S-201,
        // M-301) and, for A-101, through the re-plotted bulletin and back.
        let folder = p.folder();
        let cd_take = crate::takeoff::Takeoff::load(&crate::takeoff::Takeoff::sidecar_path(&folder.join("sample-cd.pdf")));
        for iss in &p.data.issues {
            if let Some(r) = &iss.report {
                let n = r.carried();
                notes.push(format!("carried onto {}: {} takeoffs, {} markups, {} to review", iss.name, n.measures, n.markups, n.review));
            }
        }
        match &cd_take {
            Some(t) => {
                let a101 = t.items.iter().find(|m| m.sheet == 1).map(|m| m.points.clone());
                let s201: Vec<(crate::takeoff::Kind, bool)> = t.items.iter().filter(|m| m.sheet == 2).map(|m| (m.kind, t.review_items.contains(&m.id))).collect();
                let m301 = t.markups.iter().find(|m| m.sheet == 3).map(|m| t.review_markups.contains(&m.id));
                notes.push(format!("CD takeoff: A-101 length {a101:?}; S-201 (kind, review) {s201:?}; M-301 markup to review {m301:?}; scales {:?}", t.scales.keys().collect::<Vec<_>>()));
                let back = a101.is_some_and(|p| (p[0][0] - 500.0).abs() < 2.0 && (p[0][1] - 600.0).abs() < 2.0 && (p[1][0] - 1200.0).abs() < 2.0);
                let flags = s201.contains(&(crate::takeoff::Kind::Area, true)) && s201.contains(&(crate::takeoff::Kind::Length, false)) && m301 == Some(true);
                if !back || !flags || t.scales.len() < 3 {
                    notes.push("ERROR: carry forward is not as expected".into());
                }
            }
            None => notes.push("ERROR: nothing was carried onto the CD set".into()),
        }
        let cd = p.data.issues.last().map(|i| p.data.register(i.id)).unwrap_or_default();
        let ok = p.data.issues.len() == 3
            && cd.iter().any(|c| matches!(c, crate::project::Change::Removed(s) if s.number.as_deref() == Some("A-102")))
            && cd.iter().any(|c| matches!(c, crate::project::Change::Renamed { new, .. } if new.number.as_deref() == Some("A-101")));
        if !ok {
            notes.push("ERROR: the project register is not as expected".into());
        }
        if let Some(sm) = self.smoke.as_mut() {
            for n in notes {
                sm.note(n);
            }
        }
    }

    /// Open one of the test PDFs that sit next to the sample set.
    fn smoke_open(&mut self, file: &str) {
        let pdf = self.smoke.as_ref().map(|s| s.pdf.with_file_name(file));
        match pdf.filter(|p| p.exists()) {
            Some(p) => {
                let _ = std::fs::remove_file(crate::takeoff::Takeoff::sidecar_path(&p));
                self.open(p);
            }
            None => {
                if let Some(sm) = self.smoke.as_mut() {
                    sm.note(format!("ERROR: tests/{file} not found"));
                }
            }
        }
    }

    fn smoke_markup(&mut self, kind: MKind, pts: Vec<[f32; 2]>, text: &str) -> Option<u64> {
        let id = self.add_markup(kind, pts, text.to_string());
        if let Some(sm) = self.smoke.as_mut() {
            sm.note(format!("added {} markup: {:?}", kind.name(), id));
        }
        id
    }
}
