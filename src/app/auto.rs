//! Auto takeoff tools.
//! * **Auto area** (`D`): click inside a room; the area fills to the walls
//!   (door openings bridged, columns cut out) using the sheet's line work.
//! * **Auto count** (`O`): drag a box around one symbol; every copy on the
//!   sheet (also turned 90/180/270°) becomes a count marker, for review.

use std::sync::mpsc::{Receiver, Sender};

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use super::tools::{Tool, Undo};
use super::{App, WM_APP_BG};
use crate::fill::{FillError, Filled};
use crate::takeoff::Kind;

/// Default widest opening auto area bridges: 4'-0" (real inches).
pub const DEFAULT_GAP_IN: f64 = 48.0;

pub type FillResult = (u64, u32, Result<Filled, FillError>);

pub struct AutoChannel {
    pub tx: Sender<FillResult>,
    pub rx: Receiver<FillResult>,
}

impl AutoChannel {
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        AutoChannel { tx, rx }
    }
}

/// Work waiting for the sheet's line work to be read.
#[derive(Clone, Copy, Debug)]
pub enum PendingAuto {
    Fill([f32; 2]),
    Count([f32; 4]),
}

impl App {
    /// The sheet's line work, if it has been read.
    fn line_work(&self) -> Option<&crate::snap::SnapIndex> {
        let d = self.doc.as_ref()?;
        self.snaps.get(&(d.id, self.takeoff_sheet()?))
    }

    /// Widest opening to bridge, page DIPs (from the sheet's scale).
    fn fill_gap_dip(&self, p: [f32; 2]) -> f32 {
        let sheet = self.takeoff_sheet().unwrap_or(0);
        let real = self.takeoff.fill_gap_in.unwrap_or(DEFAULT_GAP_IN);
        match self.takeoff.scale_at(sheet, p) {
            Some(sc) if sc.real_in_per_dip > 0.0 => (real / sc.real_in_per_dip) as f32,
            _ => 40.0,
        }
        .clamp(4.0, 400.0)
    }

    /// Click with Auto area.
    pub(super) fn auto_fill_at(&mut self, p: [f32; 2]) {
        if self.line_work().is_none() {
            self.pending_auto = Some(PendingAuto::Fill(p));
            self.status = Some("Reading the sheet's line work\u{2026}".into());
            self.update_jobs(false);
            return;
        }
        let Some(idx) = self.line_work() else { return };
        let window = 3000.0f32;
        // Only the segments near the click go to the background thread.
        let near: Vec<[[f32; 2]; 2]> = idx
            .solid_segments()
            .filter(|s| {
                let r = window; // generous: a retry may use a bigger window
                s[0][0].min(s[1][0]) < p[0] + r && s[0][0].max(s[1][0]) > p[0] - r && s[0][1].min(s[1][1]) < p[1] + r && s[0][1].max(s[1][1]) > p[1] - r
            })
            .copied()
            .collect();
        if idx.truncated {
            self.status = Some("This sheet is too dense to read every line; auto area may leak. Draw it with Area (A) if so.".into());
        }
        let gap = self.fill_gap_dip(p);
        let (doc, sheet) = (self.doc.as_ref().map(|d| d.id).unwrap_or(0), self.takeoff_sheet().unwrap_or(0));
        let tx = self.auto.tx.clone();
        let hwnd = self.hwnd.0 as isize;
        self.status = Some("Finding the area\u{2026}".into());
        self.auto_busy += 1;
        std::thread::spawn(move || {
            let mut r = crate::fill::fill(&near, p, gap, window);
            if r == Err(FillError::NotEnclosed) {
                r = crate::fill::fill(&near, p, gap, window * 2.0);
            }
            let _ = tx.send((doc, sheet, r));
            unsafe {
                let _ = PostMessageW(Some(windows::Win32::Foundation::HWND(hwnd as *mut _)), WM_APP_BG, WPARAM(0), LPARAM(0));
            }
        });
        self.invalidate();
    }

    /// Results of auto area (called from the background-message pump).
    pub(super) fn on_auto_msgs(&mut self) {
        while let Ok((doc, sheet, result)) = self.auto.rx.try_recv() {
            self.auto_busy = self.auto_busy.saturating_sub(1);
            if self.doc.as_ref().map(|d| d.id) != Some(doc) || self.takeoff_sheet() != Some(sheet) {
                continue;
            }
            match result {
                Ok(f) => {
                    let group = self.group.clone();
                    let layer = self.layer.clone();
                    let id = self.takeoff.add(sheet, Kind::Area, f.outline, &group, &layer);
                    if let Some(m) = self.takeoff.items.iter_mut().find(|m| m.id == id) {
                        m.holes = f.holes;
                    }
                    let holes = self.takeoff.items.iter().find(|m| m.id == id).map(|m| m.holes.len()).unwrap_or(0);
                    self.undo.push(Undo::Added(id));
                    self.save_takeoff();
                    self.status = Some(if holes > 0 {
                        format!("Area added with {holes} cut-out(s) for columns/shafts. Click another room, or V to edit it.")
                    } else {
                        "Area added. Click another room, or V to edit it.".into()
                    });
                }
                Err(FillError::OnLine) => self.status = Some("That's on a line \u{2014} click inside the room.".into()),
                Err(FillError::NotEnclosed) => {
                    self.status = Some(
                        "The room isn't closed: an opening wider than the bridge setting (Scale \u{25BE}), or a missing wall. Draw it with Area (A) instead.".into(),
                    )
                }
            }
        }
        self.invalidate();
    }

    /// Box drawn with Auto count.
    pub(super) fn auto_count_box(&mut self, bx: [f32; 4]) {
        let Some(sheet) = self.takeoff_sheet() else { return };
        let Some(idx) = self.line_work() else {
            self.pending_auto = Some(PendingAuto::Count(bx));
            self.status = Some("Reading the sheet's line work\u{2026}".into());
            self.update_jobs(false);
            return;
        };
        let found = crate::symbols::find(idx, bx, true);
        if found.is_empty() {
            self.status = Some("No line work found in that box \u{2014} drag it around one whole symbol.".into());
            self.invalidate();
            return;
        }
        let group = self.group.clone();
        let layer = self.layer.clone();
        let n = found.len();
        let id = self.takeoff.add(sheet, Kind::Count, found, &group, &layer);
        self.undo.push(Undo::Added(id));
        self.save_takeoff();
        self.set_tool(Tool::Select);
        self.selected = Some(id);
        self.status = Some(format!(
            "Found {n} (including the one you boxed), counted in {group}. Check them: right-click a marker to remove a wrong one."
        ));
        self.invalidate();
    }

    /// Line work arrived: run what was waiting for it.
    pub(super) fn run_pending_auto(&mut self) {
        if self.line_work().is_none() {
            return;
        }
        match self.pending_auto.take() {
            Some(PendingAuto::Fill(p)) => self.auto_fill_at(p),
            Some(PendingAuto::Count(b)) => self.auto_count_box(b),
            None => {}
        }
    }
}
