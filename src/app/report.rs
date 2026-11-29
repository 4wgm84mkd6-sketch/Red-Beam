//! Issue report (build 3.2): when an issue's sheets are known, every sheet
//! that was also in the set before is compared with its earlier version in
//! the background. Re-plotted or shifted sheets are lined up automatically.
//! The report lists the changed sheets with a thumbnail and the number of
//! changes; a click opens the overlay compare zoomed to that change.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D1_ALPHA_MODE_IGNORE;
use windows::Win32::Graphics::Direct2D::{D2D1_BITMAP_OPTIONS_NONE, D2D1_INTERPOLATION_MODE_LINEAR};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use super::{App, WM_APP_BG};
use crate::project::{ChangeBox, IssueReport, SheetDiff, SheetRef};
use crate::settings::same_path;
use crate::view::RectF;
use crate::worker::{Change, Job, JobKind};

/// Long edge of report thumbnails.
const THUMB_PX: f32 = 240.0;

static REPORT_RUN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// A small BGRA picture of a changed sheet with its changes boxed.
pub struct Thumb {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

pub enum ReportMsg {
    Sheet {
        run: u64,
        proj: PathBuf,
        issue: u64,
        diff: Option<Box<SheetDiff>>,
        failed: Option<(String, String)>,
        thumb: Option<(String, Thumb)>,
        /// Takeoffs and markups to carry onto the new sheet.
        carry: Option<Box<CarryPlan>>,
        done: usize,
        total: usize,
    },
    Done { run: u64, proj: PathBuf, issue: u64, against: u64, thumbs_only: bool },
}

pub struct ReportChannel {
    pub tx: Sender<ReportMsg>,
    pub rx: Receiver<ReportMsg>,
}

impl ReportChannel {
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        ReportChannel { tx, rx }
    }
}

/// Takeoffs and markups of an old sheet, ready for its new version.
pub struct CarryPlan {
    /// The new version's PDF and sheet.
    pub target: PathBuf,
    pub page: u32,
    /// The old sheet ("file#page"), so carrying again adds nothing twice.
    pub from: String,
    pub carried: crate::carry::Carried,
}

/// A report being built.
pub struct Running {
    /// Tells this run's messages from a cancelled earlier one's.
    pub run: u64,
    pub cancel: Arc<AtomicBool>,
    pub done: usize,
    pub total: usize,
    pub partial: IssueReport,
    pub thumbs_only: bool,
}

/// Where a click in the report wants to go: the new sheet with the old one
/// overlaid, zoomed to change `ix`. Applied in steps as files open.
#[derive(Clone, Debug)]
pub struct ReportJump {
    pub new_path: PathBuf,
    pub new_page: u32,
    pub old_path: PathBuf,
    pub old_page: u32,
    pub shift: (f32, f32),
    /// Known changes (`None`: let the compare find them).
    pub changes: Option<Vec<Change>>,
    pub empty: Vec<RectF>,
    /// Zoom to this change (`None`: keep the view).
    pub ix: Option<usize>,
}

impl App {
    /// Compare issue `id`'s sheets with the set before it, in the background.
    /// `thumbs_only`: the report exists (loaded from the project file); only
    /// draw its thumbnails again.
    pub(super) fn start_report(&mut self, id: u64, thumbs_only: bool) {
        if !crate::pdfium::available() {
            return;
        }
        let Some(p) = self.project.as_mut() else { return };
        if p.running.contains_key(&id) {
            return;
        }
        let Some(prev) = p.data.previous(id).map(|i| i.id) else { return };
        let work: Vec<(SheetRef, SheetRef)> = if thumbs_only {
            let Some(rep) = p.data.issue(id).and_then(|i| i.report.as_ref()) else { return };
            rep.changed().map(|s| (s.old.clone(), s.new.clone())).collect()
        } else {
            p.data.matched_pairs(id)
        };
        let existing: Vec<SheetDiff> = if thumbs_only { p.data.issue(id).and_then(|i| i.report.clone()).map(|r| r.sheets).unwrap_or_default() } else { Vec::new() };
        if work.is_empty() && thumbs_only {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let run = REPORT_RUN.fetch_add(1, Ordering::Relaxed);
        p.running.insert(
            id,
            Running { run, cancel: cancel.clone(), done: 0, total: work.len(), partial: IssueReport { against: prev, ..Default::default() }, thumbs_only },
        );
        let folder = p.folder();
        let (tx, proj, hwnd) = (self.report_ch.tx.clone(), p.path.clone(), self.hwnd.0 as isize);
        std::thread::spawn(move || {
            let post = || unsafe {
                let _ = PostMessageW(Some(windows::Win32::Foundation::HWND(hwnd as *mut _)), WM_APP_BG, WPARAM(0), LPARAM(0));
            };
            let mut docs: Docs = HashMap::new();
            let total = work.len();
            for (i, (old, new)) in work.into_iter().enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let msg = if thumbs_only {
                    let diff = existing.iter().find(|d| d.new == new).cloned();
                    let thumb = diff.as_ref().and_then(|d| thumbnail(&mut docs, &folder, d, &cancel).ok()).map(|t| (new.key(), t));
                    ReportMsg::Sheet { run, proj: proj.clone(), issue: id, diff: None, failed: None, thumb, carry: None, done: i + 1, total }
                } else {
                    match compare(&mut docs, &folder, &old, &new, &cancel) {
                        Ok(diff) => {
                            let thumb = if diff.design_changes().next().is_none() && diff.empty_clouds.is_empty() { None } else { thumbnail(&mut docs, &folder, &diff, &cancel).ok().map(|t| (new.key(), t)) };
                            let carry = plan_carry(&mut docs, &folder, &old, &new, &diff, &cancel).map(Box::new);
                            ReportMsg::Sheet { run, proj: proj.clone(), issue: id, diff: Some(Box::new(diff)), failed: None, thumb, carry, done: i + 1, total }
                        }
                        Err(e) => ReportMsg::Sheet { run, proj: proj.clone(), issue: id, diff: None, failed: Some((new.label(), e)), thumb: None, carry: None, done: i + 1, total },
                    }
                };
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let _ = tx.send(msg);
                post();
            }
            let _ = tx.send(ReportMsg::Done { run, proj, issue: id, against: prev, thumbs_only });
            post();
        });
        self.invalidate();
    }

    pub(super) fn on_report_msgs(&mut self) {
        while let Ok(m) = self.report_ch.rx.try_recv() {
            match m {
                ReportMsg::Sheet { run, proj, issue, diff, failed, thumb, carry, done, total } => {
                    if !self.project.as_ref().filter(|p| same_path(&p.path, &proj)).and_then(|p| p.running.get(&issue)).is_some_and(|r| r.run == run) {
                        continue;
                    }
                    // Carry first (it writes the new sheet's takeoff).
                    let counted = carry.map(|c| self.apply_carry(&c)).unwrap_or_default();
                    let Some(p) = self.project.as_mut() else { continue };
                    let Some(r) = p.running.get_mut(&issue) else { continue };
                    r.done = done;
                    r.total = total;
                    if let Some(mut d) = diff {
                        d.carried = counted;
                        r.partial.sheets.push(*d);
                    }
                    if let Some(f) = failed {
                        r.partial.failed.push(f);
                    }
                    if let Some((key, t)) = thumb {
                        p.thumbs.insert((issue, key), t);
                    }
                }
                ReportMsg::Done { run, proj, issue, against, thumbs_only } => {
                    let Some(p) = self.project.as_mut().filter(|p| same_path(&p.path, &proj)) else { continue };
                    if !p.running.get(&issue).is_some_and(|r| r.run == run) {
                        continue;
                    }
                    let Some(r) = p.running.remove(&issue) else { continue };
                    if thumbs_only {
                        continue;
                    }
                    let mut rep = IssueReport { against, ..r.partial };
                    rep.mark_title_blocks();
                    let (changed, n) = (rep.changed().count(), rep.change_count());
                    let name = p.data.issue(issue).map(|i| i.name.clone()).unwrap_or_default();
                    if let Some(iss) = p.data.issues.iter_mut().find(|i| i.id == issue) {
                        iss.report = Some(rep);
                    }
                    self.status = Some(format!("{name}: {changed} sheet{} changed, {n} change{}", if changed == 1 { "" } else { "s" }, if n == 1 { "" } else { "s" }));
                    self.save_project();
                    // Reports run one at a time, oldest issue first: an
                    // issue's carry starts from what the one before received.
                    self.refresh_reports();
                }
            }
            self.invalidate();
        }
    }

    /// The report of issue `id`: finished, or as far as it has got.
    pub(super) fn report_of(&self, id: u64) -> Option<(&IssueReport, Option<(usize, usize)>)> {
        let p = self.project.as_ref()?;
        if let Some(r) = p.running.get(&id).filter(|r| !r.thumbs_only) {
            return Some((&r.partial, Some((r.done, r.total))));
        }
        p.data.issue(id)?.report.as_ref().map(|r| (r, None))
    }

    /// Reports that should exist but don't (or lack thumbnails): start them.
    pub(super) fn refresh_reports(&mut self) {
        let Some(p) = &self.project else { return };
        let mut todo = Vec::new();
        for (i, iss) in p.data.issues.iter().enumerate() {
            if i == 0 || iss.sheets.is_empty() || p.reading.contains(&iss.id) || p.running.contains_key(&iss.id) {
                continue;
            }
            let prev = p.data.issues[i - 1].id;
            match &iss.report {
                Some(r) if r.against == prev => {
                    if r.changed().any(|s| !p.thumbs.contains_key(&(iss.id, s.new.key()))) {
                        todo.push((iss.id, true));
                    }
                }
                _ => todo.push((iss.id, false)),
            }
        }
        // Thumbnails can be drawn any time; comparisons go one at a time,
        // oldest issue first (carry forward builds on the issue before).
        let busy = p.running.values().any(|r| !r.thumbs_only);
        let mut started = busy;
        for (id, thumbs_only) in todo {
            if thumbs_only {
                self.start_report(id, true);
            } else if !started {
                self.start_report(id, false);
                started = true;
            }
        }
    }

    /// Reports after issue `id` are out of date (its sheets changed or it
    /// was removed): drop them so they are made again.
    pub(super) fn invalidate_reports_after(&mut self, date: &str) {
        let Some(p) = self.project.as_mut() else { return };
        for iss in p.data.issues.iter_mut().filter(|i| i.date.as_str() >= date) {
            iss.report = None;
            if let Some(r) = p.running.remove(&iss.id) {
                r.cancel.store(true, Ordering::Relaxed);
            }
        }
    }

    pub(super) fn cancel_reports(&mut self) {
        if let Some(p) = self.project.as_mut() {
            for (_, r) in p.running.drain() {
                r.cancel.store(true, Ordering::Relaxed);
            }
        }
    }

    pub(super) fn reports_busy(&self) -> bool {
        self.project.as_ref().is_some_and(|p| !p.running.is_empty())
    }

    /// Add a carry to the new sheet's takeoff.
    fn apply_carry(&mut self, c: &CarryPlan) -> crate::carry::CarryCount {
        self.with_takeoff(&c.target, |t| {
            let n = crate::carry::apply(t, c.page, &c.carried, &c.from);
            (n, n.measures + n.markups > 0)
        })
    }

    /// Change a drawing's takeoff wherever it lives: the open drawing, a
    /// parked tab, or the file next to the PDF (created if needed). `f`
    /// returns its result and whether it changed anything (then it's saved).
    pub(super) fn with_takeoff<R>(&mut self, pdf: &Path, f: impl FnOnce(&mut crate::takeoff::Takeoff) -> (R, bool)) -> R {
        use crate::takeoff::Takeoff;
        if self.doc.as_ref().is_some_and(|d| same_path(&d.path, pdf)) {
            let (r, changed) = f(&mut self.takeoff);
            if changed {
                self.save_takeoff();
                self.invalidate();
            }
            return r;
        }
        if let Some(t) = self.tabs.iter_mut().flatten().find(|t| t.doc.as_ref().is_some_and(|d| same_path(&d.path, pdf))) {
            let (r, changed) = f(&mut t.takeoff);
            if changed {
                self.takeoff_gen += 1;
                let path = t.takeoff_path.clone().unwrap_or_else(|| Takeoff::sidecar_path(pdf));
                if t.takeoff.save(&path).is_ok() {
                    t.takeoff_path = Some(path);
                }
            }
            return r;
        }
        let side = Takeoff::sidecar_path(pdf);
        let fallback = super::tools::local_dir().map(|d| Takeoff::fallback_path(pdf, &d));
        let mut t = Takeoff::load(&side)
            .or_else(|| fallback.as_ref().and_then(|f| Takeoff::load(f)))
            .unwrap_or_else(|| Takeoff { units: self.settings.units_default, ..Takeoff::new() });
        let (r, changed) = f(&mut t);
        if changed {
            self.takeoff_gen += 1;
            if t.save(&side).is_err() {
                if let Some(fb) = fallback {
                    if let Err(e) = t.save(&fb) {
                        self.status = Some(format!("Could not save the takeoff: {e}"));
                    }
                }
            }
        }
        r
    }

    // ------------------------------------------------------- jumping in

    /// Open sheet `si` of issue `id`'s report in compare, at change `ix`.
    pub(super) fn open_report_change(&mut self, id: u64, si: usize, ix: usize) {
        let Some(p) = &self.project else { return };
        let Some((rep, _)) = self.report_of(id) else { return };
        let Some(d) = rep.changed().nth(si) else { return };
        let folder = p.folder();
        let (new_path, old_path) = (folder.join(&d.new.file), folder.join(&d.old.file));
        for f in [&new_path, &old_path] {
            if !f.exists() {
                self.pending_error = Some(format!("This sheet's PDF isn't there any more:\n{}", f.display()));
                return;
            }
        }
        let changes = d
            .changes
            .iter()
            .map(|c| Change {
                rect: RectF::new(c.rect[0], c.rect[1], c.rect[2], c.rect[3]),
                added: c.added,
                removed: c.removed,
                clouded: if c.title_block || !rep.uses_clouds() { None } else { c.clouded },
            })
            .collect();
        let empty = d.empty_clouds.iter().map(|r| RectF::new(r[0], r[1], r[2], r[3])).collect();
        self.report_jump = Some(ReportJump { new_path, new_page: d.new.page, old_path, old_page: d.old.page, shift: d.shift, changes: Some(changes), empty, ix: Some(ix) });
        self.try_report_jump();
    }

    /// Take the next step of a report jump; called again as files open.
    pub(super) fn try_report_jump(&mut self) {
        let Some(j) = self.report_jump.clone() else { return };
        // 1. The new sheet's file.
        if !self.doc.as_ref().is_some_and(|d| same_path(&d.path, &j.new_path)) {
            if self.opening.as_ref().is_some_and(|o| same_path(&o.1, &j.new_path)) {
                return;
            }
            if self.restore.as_ref().is_some_and(|r| same_path(&r.path, &j.new_path)) {
                self.open(j.new_path.clone()); // keeps the view (sheet history)
            } else {
                self.open_at(j.new_path.clone(), j.new_page);
            }
            return;
        }
        if self.doc.as_ref().is_some_and(|d| d.current != j.new_page) {
            self.go_to_page(j.new_page as i64);
        }
        // 2. The old sheet's file, as the compared revision.
        let cmp_path = self.cmp.as_ref().and_then(|c| c.doc.as_ref().map(|d| d.path.clone()).or(c.opening.as_ref().map(|o| o.1.clone())));
        if !cmp_path.is_some_and(|p| same_path(&p, &j.old_path)) {
            self.start_compare(j.old_path.clone());
        }
        let key = (j.old_page, j.new_page);
        let Some(c) = self.cmp.as_mut() else {
            self.report_jump = None;
            return;
        };
        c.mode = super::CmpMode::Overlay;
        c.offset = j.old_page as i64 - j.new_page as i64;
        if let Some(ch) = &j.changes {
            c.changes.insert(key, ch.clone());
            c.shifts.insert(key, j.shift);
            c.empty_clouds.insert(key, j.empty.clone());
        }
        if c.doc.is_none() {
            return; // still opening; called again when it has
        }
        // 3. Zoom to the change.
        self.report_jump = None;
        c.change_ix = None;
        match (j.ix, j.changes.as_deref()) {
            (Some(ix), Some(ch)) if !ch.is_empty() => {
                c.change_ix = Some(ix.min(ch.len() - 1));
                self.go_to_change(0);
            }
            // Only an empty cloud: show it.
            (Some(_), _) => {
                if let Some(r) = j.empty.first() {
                    self.zoom_to_rect(*r);
                }
            }
            (None, _) => {}
        }
        self.update_jobs(true);
        self.invalidate();
    }

    // ------------------------------------------------------------ export

    /// Rows of the issue report PDF.
    pub(super) fn export_issue_report(&mut self, id: u64, path: PathBuf) {
        let Some(p) = &self.project else { return };
        let Some(iss) = p.data.issue(id) else { return };
        let prev = p.data.previous(id).map(|i| i.name.clone()).unwrap_or_default();
        let mut rows = vec![vec!["Sheet".to_string(), "Title".into(), "What happened".into(), "Changes".into(), "Not clouded".into(), "Empty clouds".into(), "Delta".into(), "Aligned by".into()]];
        let clouds_used = iss.report.as_ref().is_some_and(|r| r.uses_clouds());
        let report = iss.report.as_ref();
        for ch in p.data.register(id) {
            let sh = ch.sheet().clone();
            let num = sh.number.clone().unwrap_or_else(|| format!("p{}", sh.page + 1));
            let title = sh.title.clone().unwrap_or_default();
            let diff = report.and_then(|r| r.sheets.iter().find(|d| d.new == sh));
            let blank = || (String::new(), String::new(), String::new(), String::new(), String::new());
            let (what, (n, unclouded, empty, delta, moved)) = match (&ch, diff) {
                (crate::project::Change::Added(_), _) => ("Added".to_string(), blank()),
                (crate::project::Change::Removed(_), _) => ("Removed".to_string(), blank()),
                (c, Some(d)) => {
                    let renamed = matches!(c, crate::project::Change::Renamed { .. });
                    let k = d.design_changes().count();
                    let what = match (renamed, k == 0) {
                        (true, true) => "Renamed".to_string(),
                        (true, false) => "Renamed, drawing changed".to_string(),
                        (false, true) => "No change".to_string(),
                        (false, false) => "Drawing changed".to_string(),
                    };
                    let moved = if d.shift == (0.0, 0.0) { String::new() } else { format!("{:.2}\", {:.2}\"", d.shift.0 / 96.0, d.shift.1 / 96.0) };
                    let unclouded = if clouds_used { d.changes.iter().filter(|c| c.unclouded()).count().to_string() } else { String::new() };
                    let empty = if d.empty_clouds.is_empty() { String::new() } else { d.empty_clouds.len().to_string() };
                    (what, (k.to_string(), unclouded, empty, d.deltas().join(", "), moved))
                }
                (_, None) => ("Not compared".to_string(), blank()),
            };
            rows.push(vec![num, title, what, n, unclouded, empty, delta, moved]);
        }
        let subtitle = match report {
            Some(r) => {
                let clouds = if r.uses_clouds() { format!("; {} not clouded, {} empty clouds", r.unclouded(), r.empty_clouds()) } else { "; no revision clouds found".into() };
                format!("{} \u{00B7} {} \u{00B7} compared with {prev}: {} of {} sheets changed, {} changes{clouds}", iss.phase.name(), iss.date, r.changed().count(), r.sheets.len(), r.change_count())
            }
            None => format!("{} \u{00B7} {}", iss.phase.name(), iss.date),
        };
        let widths = [60.0, 200.0, 130.0, 55.0, 70.0, 70.0, 55.0, 80.0];
        let n = rows.len() - 1;
        let result = crate::pdfium::table_pdf(&format!("{} \u{2014} {}", p.data.name, iss.name), &subtitle, &rows, &widths)
            .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()));
        match result {
            Ok(()) => self.pending_info = Some(format!("Saved the issue report ({n} sheets) to\n{}", path.display())),
            Err(e) => self.pending_error = Some(format!("Could not write {}:\n{e}", path.display())),
        }
    }

    // ---------------------------------------------------------- painting

    /// Amber frame and tag around an item carried onto a changed area.
    pub(super) fn paint_review(&self, pts: &[[f32; 2]]) {
        self.paint_review_labeled(pts, "REVIEW");
    }

    pub(super) fn paint_review_labeled(&self, pts: &[[f32; 2]], label: &str) {
        if pts.is_empty() {
            return;
        }
        let s = self.s();
        let (a, b) = pts.iter().fold(([f32::MAX, f32::MAX], [f32::MIN, f32::MIN]), |(a, b), p| ([a[0].min(p[0]), a[1].min(p[1])], [b[0].max(p[0]), b[1].max(p[1])]));
        let (p, q) = (self.to_screen(a), self.to_screen(b));
        let pad = 10.0 * s;
        let r = RectF::new(p[0] - pad, p[1] - pad, q[0] + pad, q[1] + pad);
        unsafe {
            self.brush.SetColor(&super::rgb(0xf9a825, 0.95));
            self.gfx.ctx.DrawRectangle(&super::d2r(&r), &self.brush, 2.5 * s, None);
        }
        let w = (16.0 + 7.5 * label.chars().count() as f32) * s;
        let tag = RectF::new(r.r - w, r.b, r.r, r.b + 18.0 * s);
        self.fill(&tag, 0xf9a825, 0.95);
        self.text(label, &self.fonts.label, &tag, 0x000000);
    }

    /// Draw a report thumbnail into `r` (aspect kept, centred).
    pub(super) fn paint_thumb(&self, t: &Thumb, r: &RectF) {
        let props = crate::gfx::bitmap_props(D2D1_ALPHA_MODE_IGNORE, D2D1_BITMAP_OPTIONS_NONE);
        let size = windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U { width: t.w, height: t.h };
        let Ok(bmp) = (unsafe { self.gfx.ctx.CreateBitmap(size, Some(t.px.as_ptr() as *const _), t.w * 4, &props) }) else { return };
        let k = (r.w() / t.w as f32).min(r.h() / t.h as f32);
        let (w, h) = (t.w as f32 * k, t.h as f32 * k);
        let dst = RectF::new(r.l + (r.w() - w) / 2.0, r.t + (r.h() - h) / 2.0, r.l + (r.w() + w) / 2.0, r.t + (r.h() + h) / 2.0);
        unsafe {
            self.gfx.ctx.DrawBitmap(&bmp, Some(&super::d2r(&dst)), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
        }
    }
}

/// Plan carrying the old sheet's takeoffs and markups onto the new one.
fn plan_carry(docs: &mut Docs, folder: &Path, old: &SheetRef, new: &SheetRef, diff: &SheetDiff, cancel: &AtomicBool) -> Option<CarryPlan> {
    use crate::takeoff::Takeoff;
    let op = folder.join(&old.file);
    let side = Takeoff::sidecar_path(&op);
    let fallback = super::tools::local_dir().map(|d| Takeoff::fallback_path(&op, &d));
    let t = Takeoff::load(&side).or_else(|| fallback.and_then(|f| Takeoff::load(&f)))?;
    if !t.items.iter().any(|m| m.sheet == old.page) && !t.markups.iter().any(|m| m.sheet == old.page) {
        return None;
    }
    // Line work of both versions, to move points that sat on a corner
    // onto the matching corner of the new drawing.
    let np = folder.join(&new.file);
    let index = |docs: &mut Docs, path: &Path, page: u32| -> Option<crate::snap::SnapIndex> {
        let size = page_size(docs, path, page).ok()?;
        let (doc, _) = open(docs, path).ok()?;
        let (segs, dashed) = doc.line_work(page, size, cancel).ok()??;
        Some(crate::snap::SnapIndex::build_flagged(&segs, &dashed, 8.0))
    };
    let (oi, ni) = (index(docs, &op, old.page), index(docs, &np, new.page));
    let resnap = |p: [f32; 2], q: [f32; 2]| -> Option<[f32; 2]> {
        let (oi, ni) = (oi.as_ref()?, ni.as_ref()?);
        let (_, k) = oi.snap(p, 1.5)?;
        if k != crate::snap::SnapKind::Endpoint {
            return None;
        }
        let (s, k2) = ni.snap(q, 8.0)?;
        (k2 == crate::snap::SnapKind::Endpoint).then_some(s)
    };
    let changes: Vec<[f32; 4]> = diff.changes.iter().map(|c| c.rect).collect();
    let carried = crate::carry::plan(&t, old.page, diff.shift, &changes, &resnap);
    Some(CarryPlan { target: np, page: new.page, from: format!("{}#{}", old.file.display(), old.page + 1), carried })
}

/// A PDF open in the report thread, with its page sizes.
type OpenDoc = (crate::pdfium::Document, Vec<(f32, f32)>);
type Docs = HashMap<PathBuf, OpenDoc>;

/// A shared-scale render of one page.
fn render(docs: &mut Docs, path: &Path, page: u32, w: u32, h: u32, scale: f32, cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    let (doc, sizes) = open(docs, path)?;
    let size = *sizes.get(page as usize).ok_or("sheet missing")?;
    let job = Job { doc_id: 0, page, kind: JobKind::Base, prefetch: false, src: RectF::new(0.0, 0.0, w as f32 / scale, h as f32 / scale), w, h, scale, pair: None };
    doc.render(&job, size, cancel)?.ok_or_else(|| "cancelled".into())
}

fn open<'a>(docs: &'a mut Docs, path: &Path) -> Result<&'a mut OpenDoc, String> {
    if !docs.contains_key(path) {
        let d = crate::pdfium::Document::open(path)?;
        docs.insert(path.to_path_buf(), d);
    }
    docs.get_mut(path).ok_or_else(|| "not open".into())
}

fn page_size(docs: &mut Docs, path: &Path, page: u32) -> Result<(f32, f32), String> {
    open(docs, path)?.1.get(page as usize).copied().ok_or_else(|| "sheet missing".into())
}

/// Compare one sheet with its earlier version (as the live compare does,
/// clouds included).
fn compare(docs: &mut Docs, folder: &Path, old: &SheetRef, new: &SheetRef, cancel: &AtomicBool) -> Result<SheetDiff, String> {
    let (op, np) = (folder.join(&old.file), folder.join(&new.file));
    let (so, sn) = (page_size(docs, &op, old.page)?, page_size(docs, &np, new.page)?);
    let found = if op == np {
        let (doc, _) = open(docs, &np)?;
        crate::worker::compare_sheets(doc, new.page, sn, None, old.page, so, cancel)?
    } else {
        // Two different files: take the new one out while the old is borrowed.
        let mut nd = docs.remove(&np).ok_or("not open")?;
        let r = open(docs, &op).and_then(|(od, _)| crate::worker::compare_sheets(&mut nd.0, new.page, sn, Some(od), old.page, so, cancel));
        docs.insert(np.clone(), nd);
        r?
    };
    let found = found.ok_or("cancelled")?;
    let empty_clouds = found.empty_clouds().map(|c| c.rect).collect();
    Ok(SheetDiff {
        new: new.clone(),
        old: old.clone(),
        shift: found.shift,
        changes: found
            .changes
            .iter()
            .map(|c| ChangeBox { rect: [c.rect.l, c.rect.t, c.rect.r, c.rect.b], added: c.added, removed: c.removed, clouded: Some(c.clouded == Some(true)), title_block: false })
            .collect(),
        clouds: found.clouds,
        empty_clouds,
        carried: Default::default(),
    })
}

/// The new sheet, small, with its changes boxed in red.
fn thumbnail(docs: &mut Docs, folder: &Path, d: &SheetDiff, cancel: &AtomicBool) -> Result<Thumb, String> {
    let np = folder.join(&d.new.file);
    let (pw, ph) = page_size(docs, &np, d.new.page)?;
    let scale = THUMB_PX / pw.max(ph);
    let (w, h) = ((pw * scale).ceil().max(1.0) as u32, (ph * scale).ceil().max(1.0) as u32);
    let mut px = render(docs, &np, d.new.page, w, h, scale, cancel)?;
    for c in &d.changes {
        let [l, t, r, b] = c.rect;
        let (x0, y0) = (((l * scale) as i32 - 3).max(0) as u32, ((t * scale) as i32 - 3).max(0) as u32);
        let (x1, y1) = (((r * scale) as u32 + 3).min(w - 1), ((b * scale) as u32 + 3).min(h - 1));
        let mut put = |x: u32, y: u32| {
            let i = ((y * w + x) * 4) as usize;
            px[i..i + 4].copy_from_slice(&[0x30, 0x30, 0xe0, 0xff]);
        };
        for x in x0..=x1 {
            for k in 0..2 {
                put(x, (y0 + k).min(h - 1));
                put(x, y1.saturating_sub(k));
            }
        }
        for y in y0..=y1 {
            for k in 0..2 {
                put((x0 + k).min(w - 1), y);
                put(x1.saturating_sub(k), y);
            }
        }
    }
    Ok(Thumb { w, h, px })
}
