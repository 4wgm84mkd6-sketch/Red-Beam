//! The first-pass review of an issue's sheets: a table with the sheet
//! number and the sheet name in separate cells. Click a row to select it
//! (the page opens and Red-Beam highlights where on the sheet it found the
//! number and the name, until you click elsewhere); click again, press F2
//! or Enter to edit: Tab moves between the number and the name, Enter
//! saves, Esc cancels, Up / Down move through the list. A name typed for a
//! sheet carries to its later versions until changed again.

use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VIRTUAL_KEY, VK_BACK, VK_DOWN, VK_ESCAPE, VK_F2, VK_RETURN, VK_SHIFT, VK_TAB, VK_UP};

use super::{App, ACCENT, TEXT, TEXT_DIM};
use crate::project::NumSource;
use crate::settings::same_path;
use crate::sheets::normalize;
use crate::view::RectF;

/// A row being edited: its two cells.
#[derive(Clone, Debug)]
pub struct SheetEdit {
    pub issue: u64,
    pub index: usize,
    /// 0 = sheet number, 1 = sheet name.
    pub field: usize,
    pub cells: [String; 2],
}

/// Width of the sheet-number column (DIPs, before UI scale).
pub const NUM_W: f32 = 84.0;

impl App {
    /// The page `index` of issue `id`, in the order the PDFs came in.
    pub(super) fn select_sheet(&mut self, id: u64, index: usize) {
        self.commit_sheet_edit();
        self.sheet_sel = Some((id, index));
        if let Some(sh) = self.project.as_ref().and_then(|p| p.data.issue(id)).and_then(|i| i.sheets.get(index)).cloned() {
            self.open_project_sheet(&sh);
        }
        self.invalidate();
    }

    pub(super) fn start_sheet_edit(&mut self, field: usize) {
        let Some((id, index)) = self.sheet_sel else { return };
        let Some(sh) = self.project.as_ref().and_then(|p| p.data.issue(id)).and_then(|i| i.sheets.get(index)) else { return };
        self.sheet_edit = Some(SheetEdit { issue: id, index, field, cells: [sh.number.clone().unwrap_or_default(), sh.title.clone().unwrap_or_default()] });
        self.invalidate();
    }

    /// Save the row being edited (if any). An empty number leaves the page
    /// unnumbered; a changed name carries to the sheet's later versions.
    pub(super) fn commit_sheet_edit(&mut self) {
        let Some(e) = self.sheet_edit.take() else { return };
        let number = e.cells[0].trim().to_string();
        let title = e.cells[1].trim().to_string();
        let Some(p) = self.project.as_ref() else { return };
        let Some(iss) = p.data.issue(e.issue) else { return };
        let Some(old) = iss.sheets.get(e.index) else { return };
        let (old_n, old_t) = (old.number.clone().unwrap_or_default(), old.title.clone().unwrap_or_default());
        if number == old_n && title == old_t {
            return;
        }
        let date = iss.date.clone();
        let renamed = !number.is_empty() && title != old_t;
        self.change_sheet(e.issue, e.index, |s| {
            s.number = (!number.is_empty()).then(|| number.clone());
            s.title = (!title.is_empty()).then(|| title.clone());
            s.manual = true;
            s.skip = false;
            s.from = NumSource::Typed;
        });
        if renamed {
            if let Some(p) = self.project.as_mut() {
                p.data.rename(&number, &title, &date);
            }
            self.save_project();
        }
    }

    /// Keys for the sheet table. Returns true if used.
    pub(super) fn sheet_table_key(&mut self, vk: VIRTUAL_KEY) -> bool {
        if self.sheet_sel.is_none() {
            return false;
        }
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        if let Some(e) = self.sheet_edit.as_mut() {
            match vk {
                VK_TAB => e.field = if shift { e.field.saturating_sub(1) } else { (e.field + 1).min(1) },
                VK_RETURN => self.commit_sheet_edit(),
                VK_ESCAPE => self.sheet_edit = None,
                VK_BACK => {
                    let f = e.field;
                    e.cells[f].pop();
                }
                VK_UP | VK_DOWN => {
                    self.commit_sheet_edit();
                    self.move_sheet_sel(if vk == VK_UP { -1 } else { 1 });
                    self.start_sheet_edit(0);
                }
                // Everything else arrives as characters.
                _ => return vk != VK_F2,
            }
            self.invalidate();
            return true;
        }
        match vk {
            VK_F2 | VK_RETURN => self.start_sheet_edit(0),
            VK_UP => self.move_sheet_sel(-1),
            VK_DOWN => self.move_sheet_sel(1),
            VK_ESCAPE => self.sheet_sel = None,
            _ => return false,
        }
        self.invalidate();
        true
    }

    /// Typing into the cell being edited. Returns true if used.
    pub(super) fn sheet_table_char(&mut self, c: char) -> bool {
        let Some(e) = self.sheet_edit.as_mut() else { return false };
        if c.is_control() {
            return true; // Tab, Enter, Backspace come as keys
        }
        let f = e.field;
        if e.cells[f].chars().count() < 200 {
            e.cells[f].push(c);
        }
        self.invalidate();
        true
    }

    fn move_sheet_sel(&mut self, by: i64) {
        let Some((id, index)) = self.sheet_sel else { return };
        let Some(n) = self.project.as_ref().and_then(|p| p.data.issue(id)).map(|i| i.sheets.len()) else { return };
        let next = (index as i64 + by).clamp(0, n as i64 - 1) as usize;
        if next != index {
            self.select_sheet(id, next);
        }
    }

    /// Clicking anything but the selected row ends the selection and its
    /// highlight (and saves an edit in progress).
    pub(super) fn sheet_click_elsewhere(&mut self) {
        if self.sheet_sel.is_some() {
            self.commit_sheet_edit();
            self.sheet_sel = None;
            self.invalidate();
        }
    }

    // ---------------------------------------------------------- painting

    /// One row of the sheet table: number cell, name cell, and a "…" for
    /// the menu. `r` is the row; returns nothing.
    pub(super) fn paint_sheet_row(&self, id: u64, k: usize, r: &RectF, hover: bool) {
        let s = self.s();
        let Some(iss) = self.project.as_ref().and_then(|p| p.data.issue(id)) else { return };
        let Some(sh) = iss.sheets.get(k) else { return };
        let selected = self.sheet_sel == Some((id, k));
        let editing = self.sheet_edit.as_ref().filter(|e| e.issue == id && e.index == k);
        if selected {
            self.fill(r, 0x3d2a2a, 1.0);
            self.fill(&RectF::new(r.l, r.t, r.l + 3.0 * s, r.b), ACCENT, 1.0);
        } else if hover {
            self.fill(r, 0x33373d, 1.0);
        }
        let dup = sh.number.as_deref().is_some_and(|n| iss.duplicates().contains(&normalize(n)));
        let warn = !sh.skip && (sh.number.is_none() || dup);
        let num_r = RectF::new(r.l + 6.0 * s, r.t, r.l + NUM_W * s, r.b);
        let name_r = RectF::new(r.l + (NUM_W + 4.0) * s, r.t, r.r - 26.0 * s, r.b);
        let dots = RectF::new(r.r - 24.0 * s, r.t, r.r, r.b);
        if let Some(e) = editing {
            // Two edit boxes; the active one framed, with a caret.
            for (f, cr) in [(0usize, &num_r), (1, &name_r)] {
                let bx = RectF::new(cr.l - 2.0 * s, cr.t + 2.0 * s, cr.r - 2.0 * s, cr.b - 2.0 * s);
                self.fill(&bx, 0x111315, 1.0);
                if e.field == f {
                    unsafe {
                        self.brush.SetColor(&super::rgb(ACCENT, 1.0));
                        self.gfx.ctx.DrawRectangle(&super::d2r(&bx), &self.brush, 1.5 * s, None);
                    }
                }
                let caret = if e.field == f { "\u{2502}" } else { "" };
                self.text(&format!("{}{caret}", e.cells[f]), &self.fonts.small, &RectF::new(bx.l + 4.0 * s, bx.t + 2.0 * s, bx.r - 2.0 * s, bx.b), TEXT);
            }
        } else {
            let (num, num_c) = match &sh.number {
                _ if sh.skip => ("\u{2014}".to_string(), TEXT_DIM),
                Some(n) => (n.clone(), if dup { 0xf0a050 } else { TEXT }),
                None => ("\u{26A0} ?".to_string(), 0xf0a050),
            };
            self.text(&num, &self.fonts.small, &RectF::new(num_r.l, num_r.t + 4.0 * s, num_r.r, num_r.b), num_c);
            let name = if sh.skip {
                "left out (not a drawing sheet)".to_string()
            } else {
                let mut t = sh.title.clone().unwrap_or_default();
                if dup {
                    t.push_str("   \u{26A0} number used twice");
                } else if sh.number.is_none() {
                    t = format!("no sheet number  \u{00B7}  {}", sh.file.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default());
                }
                t
            };
            let tag = if sh.manual { "  \u{270E}" } else { "" };
            self.text(&format!("{name}{tag}"), &self.fonts.small, &RectF::new(name_r.l, name_r.t + 4.0 * s, name_r.r, name_r.b), if sh.skip { TEXT_DIM } else if warn { 0xf0a050 } else { TEXT });
        }
        self.text("\u{22EF}", &self.fonts.ui_center, &dots, if hover { TEXT } else { TEXT_DIM });
    }

    /// Which part of a sheet row a click hit: 0 number, 1 name, 2 menu.
    pub(super) fn sheet_row_part(&self, r: &RectF, x: f32) -> usize {
        let s = self.s();
        if x >= r.r - 26.0 * s {
            2
        } else if x < r.l + NUM_W * s {
            0
        } else {
            1
        }
    }

    /// Where on the selected sheet its number and name were found:
    /// a temporary highlight, drawn over the page.
    pub(super) fn paint_sheet_marks(&self) {
        let s = self.s();
        let Some((id, k)) = self.sheet_sel else { return };
        let Some(p) = &self.project else { return };
        let Some(sh) = p.data.issue(id).and_then(|i| i.sheets.get(k)) else { return };
        let Some(doc) = &self.doc else { return };
        if doc.current != sh.page || !same_path(&doc.path, &p.folder().join(&sh.file)) {
            return;
        }
        let (number, title) = match &self.sheet_edit {
            Some(e) if e.issue == id && e.index == k => (e.cells[0].clone(), e.cells[1].clone()),
            _ => (sh.number.clone().unwrap_or_default(), sh.title.clone().unwrap_or_default()),
        };
        let words = self.texts.get(&(doc.id, sh.page));
        let mut note = String::new();
        let mut num_rect: Option<[f32; 4]> = None;
        if let Some(words) = words {
            // The number: the biggest printing of it (the title block's).
            let key = normalize(&number);
            if !key.is_empty() {
                num_rect = words.iter().filter(|w| normalize(&w.text) == key).max_by(|a, b| (a.rect[3] - a.rect[1]).total_cmp(&(b.rect[3] - b.rect[1]))).map(|w| w.rect);
                // Split words ("S0" "-02") or a number set as two words.
                if num_rect.is_none() {
                    for pair in words.windows(2) {
                        if normalize(&format!("{}{}", pair[0].text, pair[1].text)) == key {
                            let (a, b) = (pair[0].rect, pair[1].rect);
                            num_rect = Some([a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]);
                            break;
                        }
                    }
                }
            }
            // The name's words, near the number when it was found.
            let toks: Vec<String> = title.split(|c: char| !c.is_alphanumeric()).filter(|t| t.len() >= 2).map(|t| t.to_uppercase()).collect();
            let (pw, ph) = doc.pages[sh.page as usize];
            let near = |r: &[f32; 4]| match num_rect {
                Some(n) => (r[0] + r[2] - n[0] - n[2]).abs() / 2.0 < pw * 0.25 && (r[1] + r[3] - n[1] - n[3]).abs() / 2.0 < ph * 0.35,
                None => true,
            };
            let title_rects: Vec<[f32; 4]> = words
                .iter()
                .filter(|w| near(&w.rect) && toks.iter().any(|t| w.text.to_uppercase().trim_matches(|c: char| !c.is_alphanumeric()) == t))
                .map(|w| w.rect)
                .collect();
            for r in &title_rects {
                let sr = self.view.page_to_screen(&RectF::new(r[0], r[1], r[2], r[3]));
                let sr = RectF::new(sr.l - 3.0 * s, sr.t - 2.0 * s, sr.r + 3.0 * s, sr.b + 2.0 * s);
                self.fill(&sr, 0x1e88e5, 0.22);
                unsafe {
                    self.brush.SetColor(&super::rgb(0x1e88e5, 0.9));
                    self.gfx.ctx.DrawRectangle(&super::d2r(&sr), &self.brush, 1.5 * s, None);
                }
            }
            if let Some(r) = num_rect {
                let sr = self.view.page_to_screen(&RectF::new(r[0], r[1], r[2], r[3]));
                let sr = RectF::new(sr.l - 4.0 * s, sr.t - 3.0 * s, sr.r + 4.0 * s, sr.b + 3.0 * s);
                self.fill(&sr, ACCENT, 0.18);
                unsafe {
                    self.brush.SetColor(&super::rgb(ACCENT, 1.0));
                    self.gfx.ctx.DrawRectangle(&super::d2r(&sr), &self.brush, 2.5 * s, None);
                }
                let tag = RectF::new(sr.l, sr.t - 20.0 * s, sr.l + 120.0 * s, sr.t - 2.0 * s);
                self.fill(&tag, ACCENT, 1.0);
                self.text("Sheet number", &self.fonts.label, &tag, 0xffffff);
            } else if !number.is_empty() {
                note = format!("\u{26A0} \u{201C}{number}\u{201D} isn't printed on this sheet");
            }
            if !title.is_empty() && title_rects.is_empty() {
                if !note.is_empty() {
                    note.push_str("; ");
                }
                note.push_str("the name isn't printed on it either");
            }
        } else {
            note = "Reading the sheet's text\u{2026}".into();
        }
        // A line at the top of the drawing: where the number came from.
        let (cw, _) = self.canvas();
        let src = if sh.manual { "typed by you".to_string() } else { sh.from.name().to_string() };
        let line = match (number.is_empty(), note.is_empty()) {
            (true, _) => "No sheet number yet \u{2014} press F2 to type it".to_string(),
            (false, true) => format!("{number}  {title}   \u{00B7}   {src}   \u{00B7}   F2 to edit"),
            (false, false) => format!("{number}  {title}   \u{00B7}   {src}   \u{00B7}   {note}"),
        };
        let l = self.left_inset();
        let bar = RectF::new(l + 12.0 * s, self.top_inset() + 8.0 * s, cw - 12.0 * s, self.top_inset() + 34.0 * s);
        self.fill(&bar, 0x101214, 0.88);
        self.text(&line, &self.fonts.ui, &RectF::new(bar.l + 10.0 * s, bar.t + 4.0 * s, bar.r - 8.0 * s, bar.b), if note.is_empty() || note.starts_with("Reading") { TEXT } else { 0xf9d06a });
    }
}
