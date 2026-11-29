//! Sheet history (build 3.4): every version of the sheet on screen, one
//! card per issue, on a timeline along the bottom of the drawing. The
//! strip scrolls sideways (mouse wheel or drag). Clicking a card opens
//! that version with the one before it overlaid, changes highlighted, at
//! the same zoom and position, so you can scrub through a sheet's life.
//! Ctrl+H shows or hides it; Ctrl+Shift+Left / Right step through.

use super::report::ReportJump;
use super::{App, Restore, ACCENT, BTN_BG, TEXT, TEXT_DIM};
use crate::project::{Phase, SheetRef};
use crate::settings::same_path;
use crate::view::RectF;
use crate::worker::Change;

const STRIP_H: f32 = 74.0;
const CARD_W: f32 = 176.0;
const LABEL_W: f32 = 118.0;

/// One version of the sheet.
#[derive(Clone, Debug)]
pub struct Version {
    pub issue: u64,
    pub name: String,
    pub date: String,
    pub phase: Phase,
    pub sheet: SheetRef,
    /// Changes from the version before, if the issue report has them.
    pub changes: Option<usize>,
}

pub struct SheetHistory {
    pub number: String,
    pub title: Option<String>,
    pub versions: Vec<Version>,
    pub ix: usize,
    /// Sideways scroll of the cards (px).
    pub scroll: f32,
    /// Drag-to-scroll in progress: (mouse x, scroll) at the start.
    pub drag: Option<(f32, f32)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum HistHit {
    Card(usize),
    Close,
    Strip,
}

impl App {
    /// The sheet number on screen (from its name, or from the project).
    fn current_number(&self) -> Option<String> {
        let doc = self.doc.as_ref()?;
        if let Some(n) = doc.names.get(doc.current as usize).and_then(|n| n.number.clone()) {
            return Some(n);
        }
        let p = self.project.as_ref()?;
        let folder = p.folder();
        p.data.issues.iter().flat_map(|i| &i.sheets).find(|s| s.page == doc.current && same_path(&folder.join(&s.file), &doc.path)).and_then(|s| s.number.clone())
    }

    pub(super) fn toggle_history(&mut self) {
        if self.history.take().is_some() {
            self.invalidate();
            return;
        }
        self.open_history();
    }

    /// Show the timeline for the sheet on screen.
    pub(super) fn open_history(&mut self) {
        let Some(p) = &self.project else {
            self.pending_info = Some("Sheet history needs a project: open or create one in the Project tab, then add its issues.".into());
            return;
        };
        let Some(number) = self.current_number() else {
            self.status = Some("This sheet has no sheet number, so its other versions can't be found.".into());
            return;
        };
        let versions: Vec<Version> = p
            .data
            .history(&number)
            .into_iter()
            .map(|(iss, sh)| {
                let changes = iss.report.as_ref().and_then(|r| r.sheets.iter().find(|d| &d.new == sh)).map(|d| d.design_changes().count());
                Version { issue: iss.id, name: iss.name.clone(), date: iss.date.clone(), phase: iss.phase, sheet: sh.clone(), changes }
            })
            .collect();
        if versions.is_empty() {
            self.status = Some(format!("{number} isn't in any issue of the project yet."));
            return;
        }
        let folder = p.folder();
        let doc = self.doc.as_ref();
        let ix = versions
            .iter()
            .position(|v| doc.is_some_and(|d| d.current == v.sheet.page && same_path(&folder.join(&v.sheet.file), &d.path)))
            .unwrap_or(versions.len() - 1);
        let title = versions.last().and_then(|v| v.sheet.title.clone());
        let n = versions.len();
        self.history = Some(SheetHistory { number: number.clone(), title, versions, ix, scroll: 0.0, drag: None });
        self.ensure_card_visible();
        self.status = Some(format!("{number}: {n} version{} \u{2014} click a card, or Ctrl+Shift+\u{2190} / \u{2192}", if n == 1 { "" } else { "s" }));
        self.invalidate();
    }

    /// Step through the versions (-1 older, +1 newer).
    pub(super) fn history_step(&mut self, by: i64) {
        let Some(h) = &self.history else { return };
        let ix = (h.ix as i64 + by).clamp(0, h.versions.len() as i64 - 1) as usize;
        if ix != h.ix {
            self.history_go(ix);
        }
    }

    /// Show version `ix`: with the version before it overlaid, or on its
    /// own for the first. The zoom and position stay as they are.
    pub(super) fn history_go(&mut self, ix: usize) {
        let Some(folder) = self.project.as_ref().map(|p| p.folder()) else { return };
        let Some(h) = self.history.as_mut() else { return };
        let Some(v) = h.versions.get(ix).cloned() else { return };
        h.ix = ix;
        let prev = ix.checked_sub(1).and_then(|i| h.versions.get(i).cloned());
        self.ensure_card_visible();
        let path = folder.join(&v.sheet.file);
        if !path.exists() {
            self.pending_error = Some(format!("This version's PDF isn't there any more:\n{}", path.display()));
            return;
        }
        // Keep the view while the other file opens.
        let keep = |a: &mut App, path: &std::path::Path, page: u32| {
            a.restore = Some(Restore { path: path.to_path_buf(), page, view: a.view, fit: a.fit });
        };
        let Some(prev) = prev else {
            // The first version: just the sheet.
            self.report_jump = None;
            if self.cmp.is_some() {
                self.end_compare();
            }
            if self.doc.as_ref().is_some_and(|d| same_path(&d.path, &path)) {
                self.go_to_page(v.sheet.page as i64);
            } else {
                keep(self, &path, v.sheet.page);
                self.open(path);
            }
            self.status = Some(format!("{} \u{2014} {} ({}), the first version", h_number(self), v.name, v.date));
            self.invalidate();
            return;
        };
        let old_path = folder.join(&prev.sheet.file);
        // Use the issue report's comparison when it covers this pair.
        let found = self.project.as_ref().and_then(|p| p.data.issue(v.issue)).and_then(|i| i.report.as_ref()).and_then(|r| {
            let d = r.sheets.iter().find(|d| d.new == v.sheet && d.old == prev.sheet)?;
            let uses = r.uses_clouds();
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
        if !self.doc.as_ref().is_some_and(|d| same_path(&d.path, &path)) {
            keep(self, &path, v.sheet.page);
        }
        self.report_jump = Some(ReportJump {
            new_path: path,
            new_page: v.sheet.page,
            old_path,
            old_page: prev.sheet.page,
            shift,
            changes,
            empty,
            ix: None,
        });
        self.try_report_jump();
        let what = match v.changes {
            Some(0) => "no change".to_string(),
            Some(n) => format!("{n} change{}", if n == 1 { "" } else { "s" }),
            None => "changes being found".to_string(),
        };
        self.status = Some(format!("{} \u{2014} {} ({}) over {} ({}): {what}", h_number(self), v.name, v.date, prev.name, prev.date));
        self.invalidate();
    }

    // ------------------------------------------------------------ layout

    pub(super) fn history_rect(&self) -> Option<RectF> {
        self.history.as_ref()?;
        let (cw, ch) = self.canvas();
        Some(RectF::new(self.left_inset(), ch - STRIP_H * self.s(), cw, ch))
    }

    /// The cards' area (between the label and the close button).
    fn cards_area(&self) -> Option<RectF> {
        let r = self.history_rect()?;
        let s = self.s();
        Some(RectF::new(r.l + LABEL_W * s, r.t, r.r - 34.0 * s, r.b))
    }

    fn card_rects(&self) -> Vec<(usize, RectF)> {
        let (Some(h), Some(a)) = (&self.history, self.cards_area()) else { return Vec::new() };
        let s = self.s();
        (0..h.versions.len())
            .map(|i| {
                let x = a.l + 6.0 * s + i as f32 * (CARD_W + 8.0) * s - h.scroll;
                (i, RectF::new(x, a.t + 8.0 * s, x + CARD_W * s, a.b - 8.0 * s))
            })
            .collect()
    }

    fn max_scroll(&self) -> f32 {
        let (Some(h), Some(a)) = (&self.history, self.cards_area()) else { return 0.0 };
        let s = self.s();
        (h.versions.len() as f32 * (CARD_W + 8.0) * s + 12.0 * s - a.w()).max(0.0)
    }

    fn ensure_card_visible(&mut self) {
        let Some(a) = self.cards_area() else { return };
        let Some((_, r)) = self.card_rects().into_iter().find(|(i, _)| Some(*i) == self.history.as_ref().map(|h| h.ix)) else { return };
        let max = self.max_scroll();
        if let Some(h) = self.history.as_mut() {
            if r.l < a.l {
                h.scroll -= a.l - r.l + 6.0;
            } else if r.r > a.r {
                h.scroll += r.r - a.r + 6.0;
            }
            h.scroll = h.scroll.clamp(0.0, max);
        }
    }

    pub(super) fn history_hit(&self, x: f32, y: f32) -> Option<HistHit> {
        let r = self.history_rect()?;
        if !r.contains_pt(x, y) {
            return None;
        }
        let s = self.s();
        if x > r.r - 34.0 * s {
            return Some(HistHit::Close);
        }
        let a = self.cards_area()?;
        if a.contains_pt(x, y) {
            if let Some((i, _)) = self.card_rects().into_iter().find(|(_, c)| c.contains_pt(x, y)) {
                return Some(HistHit::Card(i));
            }
        }
        Some(HistHit::Strip)
    }

    // ------------------------------------------------------------- input

    /// Mouse down on the strip. Returns true if it was on the strip.
    pub(super) fn history_down(&mut self, x: f32, y: f32) -> bool {
        match self.history_hit(x, y) {
            None => false,
            Some(HistHit::Close) => {
                self.history = None;
                self.invalidate();
                true
            }
            Some(_) => {
                // Card clicks happen on release, so a drag can scroll instead.
                if let Some(h) = self.history.as_mut() {
                    h.drag = Some((x, h.scroll));
                }
                true
            }
        }
    }

    /// Mouse move while dragging the strip. Returns true if handled.
    pub(super) fn history_drag(&mut self, x: f32) -> bool {
        let max = self.max_scroll();
        let Some(h) = self.history.as_mut() else { return false };
        let Some((x0, s0)) = h.drag else { return false };
        h.scroll = (s0 - (x - x0)).clamp(0.0, max);
        self.invalidate();
        true
    }

    /// Mouse up: a click (no drag) on a card opens that version.
    pub(super) fn history_up(&mut self, x: f32, y: f32) -> bool {
        let Some(h) = self.history.as_mut() else { return false };
        let Some((x0, _)) = h.drag.take() else { return false };
        if (x - x0).abs() < 4.0 {
            if let Some(HistHit::Card(i)) = self.history_hit(x, y) {
                self.history_go(i);
            }
        }
        self.invalidate();
        true
    }

    /// Wheel over the strip scrolls it sideways. Returns true if handled.
    pub(super) fn history_wheel(&mut self, x: f32, y: f32, delta: f32) -> bool {
        if self.history_hit(x, y).is_none() {
            return false;
        }
        let max = self.max_scroll();
        let s = self.s();
        if let Some(h) = self.history.as_mut() {
            h.scroll = (h.scroll - delta * 120.0 * s).clamp(0.0, max);
        }
        self.invalidate();
        true
    }

    // ---------------------------------------------------------- painting

    pub(super) fn paint_history(&self) {
        let (Some(h), Some(r), Some(a)) = (&self.history, self.history_rect(), self.cards_area()) else { return };
        let s = self.s();
        let (mx, my) = (self.mouse.0 as f32, self.mouse.1 as f32);
        self.fill(&r, 0x202327, 0.96);
        self.fill(&RectF::new(r.l, r.t, r.r, r.t + 1.0), 0x4a4f55, 1.0);
        // Label.
        self.text(&format!("{} history", h.number), &self.fonts.ui, &RectF::new(r.l + 12.0 * s, r.t + 12.0 * s, a.l - 4.0 * s, r.t + 34.0 * s), TEXT);
        let sub = format!("{} version{}", h.versions.len(), if h.versions.len() == 1 { "" } else { "s" });
        self.text(&sub, &self.fonts.small, &RectF::new(r.l + 12.0 * s, r.t + 36.0 * s, a.l - 4.0 * s, r.t + 54.0 * s), TEXT_DIM);
        // Cards, clipped to their area.
        unsafe {
            self.gfx.ctx.PushAxisAlignedClip(&super::d2r(&a), windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED);
        }
        // The line the cards hang on.
        let line_y = a.t + 4.0 * s;
        self.fill(&RectF::new(a.l, line_y, a.r, line_y + 1.0), 0x4a4f55, 1.0);
        for (i, c) in self.card_rects() {
            if c.r < a.l || c.l > a.r {
                continue;
            }
            let v = &h.versions[i];
            let cur = i == h.ix;
            let hover = c.contains_pt(mx, my) && a.contains_pt(mx, my);
            self.fill(&c, if cur { 0x3d2a2a } else if hover { 0x33373d } else { BTN_BG }, 1.0);
            if cur {
                self.fill(&RectF::new(c.l, c.t, c.r, c.t + 3.0 * s), ACCENT, 1.0);
            }
            self.text(&v.name, &self.fonts.small, &RectF::new(c.l + 8.0 * s, c.t + 5.0 * s, c.r - 6.0 * s, c.t + 21.0 * s), TEXT);
            self.text(&format!("{}  \u{00B7}  {}", v.phase.short(), v.date), &self.fonts.small, &RectF::new(c.l + 8.0 * s, c.t + 21.0 * s, c.r - 6.0 * s, c.t + 37.0 * s), TEXT_DIM);
            let (what, color) = match (i, v.changes) {
                (0, _) => ("first version".to_string(), TEXT_DIM),
                (_, Some(0)) => ("no change".to_string(), TEXT_DIM),
                (_, Some(n)) => (format!("{n} change{}", if n == 1 { "" } else { "s" }), 0xf0a050),
                (_, None) => ("compare \u{25B8}".to_string(), TEXT_DIM),
            };
            self.text(&what, &self.fonts.small, &RectF::new(c.l + 8.0 * s, c.t + 37.0 * s, c.r - 6.0 * s, c.b - 2.0 * s), color);
        }
        unsafe {
            self.gfx.ctx.PopAxisAlignedClip();
        }
        // Scroll hints when cards are off to either side.
        if h.scroll > 0.5 {
            self.text("\u{25C0}", &self.fonts.ui_center, &RectF::new(a.l - 14.0 * s, a.t, a.l, a.b), TEXT_DIM);
        }
        if h.scroll < self.max_scroll() - 0.5 {
            self.text("\u{25B6}", &self.fonts.ui_center, &RectF::new(a.r, a.t, a.r + 14.0 * s, a.b), TEXT_DIM);
        }
        // Close.
        let x = RectF::new(r.r - 30.0 * s, r.t + 8.0 * s, r.r - 6.0 * s, r.t + 32.0 * s);
        let hx = x.contains_pt(mx, my);
        self.fill(&x, if hx { 0x8a2a2a } else { BTN_BG }, 1.0);
        self.text("\u{00D7}", &self.fonts.ui_center, &x, TEXT);
    }
}

fn h_number(a: &App) -> String {
    a.history.as_ref().map(|h| match &h.title {
        Some(t) => format!("{} {t}", h.number),
        None => h.number.clone(),
    }).unwrap_or_default()
}
