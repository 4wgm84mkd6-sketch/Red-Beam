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

/// Long edge of the renders that are compared (as in the live compare).
const DIFF_PX: f32 = 2500.0;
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
    Sheet { run: u64, proj: PathBuf, issue: u64, diff: Option<Box<SheetDiff>>, failed: Option<(String, String)>, thumb: Option<(String, Thumb)>, done: usize, total: usize },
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
    pub changes: Vec<Change>,
    pub ix: usize,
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
                    ReportMsg::Sheet { run, proj: proj.clone(), issue: id, diff: None, failed: None, thumb, done: i + 1, total }
                } else {
                    match compare(&mut docs, &folder, &old, &new, &cancel) {
                        Ok(diff) => {
                            let thumb = if diff.changes.is_empty() { None } else { thumbnail(&mut docs, &folder, &diff, &cancel).ok().map(|t| (new.key(), t)) };
                            ReportMsg::Sheet { run, proj: proj.clone(), issue: id, diff: Some(Box::new(diff)), failed: None, thumb, done: i + 1, total }
                        }
                        Err(e) => ReportMsg::Sheet { run, proj: proj.clone(), issue: id, diff: None, failed: Some((new.label(), e)), thumb: None, done: i + 1, total },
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
                ReportMsg::Sheet { run, proj, issue, diff, failed, thumb, done, total } => {
                    let Some(p) = self.project.as_mut().filter(|p| same_path(&p.path, &proj)) else { continue };
                    let Some(r) = p.running.get_mut(&issue).filter(|r| r.run == run) else { continue };
                    r.done = done;
                    r.total = total;
                    if let Some(d) = diff {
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
                    let rep = IssueReport { against, ..r.partial };
                    let (changed, n) = (rep.changed().count(), rep.change_count());
                    let name = p.data.issue(issue).map(|i| i.name.clone()).unwrap_or_default();
                    if let Some(iss) = p.data.issues.iter_mut().find(|i| i.id == issue) {
                        iss.report = Some(rep);
                    }
                    self.status = Some(format!("{name}: {changed} sheet{} changed, {n} change{}", if changed == 1 { "" } else { "s" }, if n == 1 { "" } else { "s" }));
                    self.save_project();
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
        for (id, thumbs_only) in todo {
            self.start_report(id, thumbs_only);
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
            .map(|c| Change { rect: RectF::new(c.rect[0], c.rect[1], c.rect[2], c.rect[3]), added: c.added, removed: c.removed })
            .collect();
        self.report_jump = Some(ReportJump { new_path, new_page: d.new.page, old_path, old_page: d.old.page, shift: d.shift, changes, ix });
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
            self.open_at(j.new_path.clone(), j.new_page);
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
        c.changes.insert(key, j.changes.clone());
        c.shifts.insert(key, j.shift);
        if c.doc.is_none() {
            return; // still opening; called again when it has
        }
        // 3. Zoom to the change.
        c.change_ix = Some(j.ix);
        self.report_jump = None;
        self.go_to_change(0);
        self.update_jobs(true);
        self.invalidate();
    }

    // ------------------------------------------------------------ export

    /// Rows of the issue report PDF.
    pub(super) fn export_issue_report(&mut self, id: u64, path: PathBuf) {
        let Some(p) = &self.project else { return };
        let Some(iss) = p.data.issue(id) else { return };
        let prev = p.data.previous(id).map(|i| i.name.clone()).unwrap_or_default();
        let mut rows = vec![vec!["Sheet".to_string(), "Title".into(), "What happened".into(), "Changes".into(), "Added ink".into(), "Removed ink".into(), "Aligned by".into()]];
        let report = iss.report.as_ref();
        for ch in p.data.register(id) {
            let sh = ch.sheet().clone();
            let num = sh.number.clone().unwrap_or_else(|| format!("p{}", sh.page + 1));
            let title = sh.title.clone().unwrap_or_default();
            let diff = report.and_then(|r| r.sheets.iter().find(|d| d.new == sh));
            let (what, n, add, rem, moved) = match (&ch, diff) {
                (crate::project::Change::Added(_), _) => ("Added".to_string(), String::new(), String::new(), String::new(), String::new()),
                (crate::project::Change::Removed(_), _) => ("Removed".to_string(), String::new(), String::new(), String::new(), String::new()),
                (c, Some(d)) => {
                    let renamed = matches!(c, crate::project::Change::Renamed { .. });
                    let what = match (renamed, d.changes.is_empty()) {
                        (true, true) => "Renamed".to_string(),
                        (true, false) => "Renamed, drawing changed".to_string(),
                        (false, true) => "No change".to_string(),
                        (false, false) => "Drawing changed".to_string(),
                    };
                    let moved = if d.shift == (0.0, 0.0) { String::new() } else { format!("{:.2}\", {:.2}\"", d.shift.0 / 96.0, d.shift.1 / 96.0) };
                    (
                        what,
                        d.changes.len().to_string(),
                        d.changes.iter().map(|c| c.added).sum::<u32>().to_string(),
                        d.changes.iter().map(|c| c.removed).sum::<u32>().to_string(),
                        moved,
                    )
                }
                (_, None) => ("Not compared".to_string(), String::new(), String::new(), String::new(), String::new()),
            };
            rows.push(vec![num, title, what, n, add, rem, moved]);
        }
        let subtitle = match report {
            Some(r) => format!("{} \u{00B7} {} \u{00B7} compared with {prev}: {} of {} sheets changed, {} changes", iss.phase.name(), iss.date, r.changed().count(), r.sheets.len(), r.change_count()),
            None => format!("{} \u{00B7} {}", iss.phase.name(), iss.date),
        };
        let widths = [70.0, 220.0, 140.0, 60.0, 70.0, 70.0, 90.0];
        let n = rows.len() - 1;
        let result = crate::pdfium::table_pdf(&format!("{} \u{2014} {}", p.data.name, iss.name), &subtitle, &rows, &widths)
            .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()));
        match result {
            Ok(()) => self.pending_info = Some(format!("Saved the issue report ({n} sheets) to\n{}", path.display())),
            Err(e) => self.pending_error = Some(format!("Could not write {}:\n{e}", path.display())),
        }
    }

    // ---------------------------------------------------------- painting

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

/// Compare one sheet with its earlier version.
fn compare(docs: &mut Docs, folder: &Path, old: &SheetRef, new: &SheetRef, cancel: &AtomicBool) -> Result<SheetDiff, String> {
    let (op, np) = (folder.join(&old.file), folder.join(&new.file));
    let (so, sn) = (page_size(docs, &op, old.page)?, page_size(docs, &np, new.page)?);
    let (pw, ph) = (sn.0.max(so.0), sn.1.max(so.1));
    let scale = DIFF_PX / pw.max(ph);
    let (w, h) = ((pw * scale).ceil() as u32, (ph * scale).ceil() as u32);
    let new_px = render(docs, &np, new.page, w, h, scale, cancel)?;
    let old_px = render(docs, &op, old.page, w, h, scale, cancel)?;
    let ((dx, dy), regions) = crate::diff::find_changes_aligned(&old_px, &new_px, w, h);
    Ok(SheetDiff {
        new: new.clone(),
        old: old.clone(),
        shift: (dx as f32 / scale, dy as f32 / scale),
        changes: regions
            .into_iter()
            .map(|r| ChangeBox { rect: [r.x0 as f32 / scale, r.y0 as f32 / scale, r.x1 as f32 / scale, r.y1 as f32 / scale], added: r.added, removed: r.removed })
            .collect(),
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
