//! Comment tracking (build 3.7): markups are tracked items with a status,
//! a due date and the RFI / ASI they're tied to. They carry forward with
//! the drawings; an open comment whose drawing changed is flagged "may be
//! addressed" to verify. The Project tab counts open, overdue and
//! may-be-addressed comments, and searches comments (and sheet names)
//! across every issue of the project.

use std::path::PathBuf;

use super::tools::{Prompt, PromptFor};
use super::App;
use crate::markup::Markup;
use crate::project::today;
use crate::settings::same_path;

/// A search result in the Project tab.
#[derive(Clone, Debug)]
pub struct Hit {
    pub issue: String,
    pub file: PathBuf,
    pub page: u32,
    pub sheet: String,
    /// The comment (none: a sheet number or title matched).
    pub markup: Option<u64>,
    pub text: String,
    pub detail: String,
}

/// Open comments on the current set: (open, overdue, may be addressed).
pub type Stats = (usize, usize, usize);

/// Cached comment counts: (takeoff generation, counts).
pub type StatsCache = std::cell::RefCell<Option<(u64, Stats)>>;

/// The comment's tracking details as one line: ref, due date, status.
pub fn tracking_line(m: &Markup, today: &str) -> String {
    let mut parts = Vec::new();
    if let Some(r) = &m.refno {
        parts.push(r.clone());
    }
    if let Some(d) = &m.due {
        parts.push(if m.overdue(today) { format!("OVERDUE (due {d})") } else { format!("due {d}") });
    }
    parts.join(" \u{00B7} ")
}

impl App {
    /// Comment counts on the set as it stands with the latest issue.
    pub(super) fn comment_stats(&self) -> Option<Stats> {
        let p = self.project.as_ref()?;
        if let Some((g, st)) = *p.stats.borrow() {
            if g == self.takeoff_gen {
                return Some(st);
            }
        }
        let last = p.data.issues.last()?.id;
        let folder = p.folder();
        let day = today();
        let set = p.data.set_at(last);
        let mut files: Vec<PathBuf> = set.iter().map(|s| folder.join(&s.file)).collect();
        files.sort();
        files.dedup();
        let (mut open, mut overdue, mut may) = (0, 0, 0);
        for f in files {
            let Some(t) = self.takeoff_snapshot(&f) else { continue };
            for m in &t.markups {
                // Only sheets that are current in the set.
                if !set.iter().any(|s| s.page == m.sheet && same_path(&folder.join(&s.file), &f)) || !m.is_open() {
                    continue;
                }
                open += 1;
                if m.overdue(&day) {
                    overdue += 1;
                }
                if t.review_markups.contains(&m.id) {
                    may += 1;
                }
            }
        }
        let st = (open, overdue, may);
        *p.stats.borrow_mut() = Some((self.takeoff_gen, st));
        Some(st)
    }

    pub(super) fn ask_project_search(&mut self) {
        let last = self.project.as_ref().and_then(|p| p.search.as_ref().map(|(q, _)| q.clone())).unwrap_or_default();
        self.prompt = Some(Prompt {
            title: "Search the project".into(),
            hint: "Comments, replies, RFI / ASI numbers and sheet names in every issue".into(),
            text: last,
            purpose: PromptFor::ProjectSearch,
        });
        self.invalidate();
    }

    /// Search every issue's comments and sheet names.
    pub(super) fn project_search(&mut self, query: String) {
        let q = query.trim().to_lowercase();
        let Some(p) = &self.project else { return };
        if q.is_empty() {
            if let Some(p) = self.project.as_mut() {
                p.search = None;
            }
            self.invalidate();
            return;
        }
        let folder = p.folder();
        let day = today();
        let mut hits = Vec::new();
        // Newest issue first: the current state of a comment comes first.
        for iss in p.data.issues.iter().rev() {
            for s in iss.sheets.iter().filter(|s| s.label().to_lowercase().contains(&q)) {
                hits.push(Hit { issue: iss.name.clone(), file: folder.join(&s.file), page: s.page, sheet: s.label(), markup: None, text: s.label(), detail: format!("sheet in {}", iss.name) });
            }
            for f in &iss.files {
                let path = folder.join(f);
                let Some(t) = self.takeoff_snapshot(&path) else { continue };
                for m in &t.markups {
                    let Some(sheet) = iss.sheets.iter().find(|s| s.page == m.sheet && same_path(&folder.join(&s.file), &path)) else { continue };
                    let hay = format!(
                        "{} {} {} {}",
                        m.text,
                        m.refno.clone().unwrap_or_default(),
                        m.author,
                        m.replies.iter().map(|r| r.text.as_str()).collect::<Vec<_>>().join(" ")
                    )
                    .to_lowercase();
                    if !hay.contains(&q) {
                        continue;
                    }
                    let mut detail = vec![m.status.name().to_string()];
                    let tr = tracking_line(m, &day);
                    if !tr.is_empty() {
                        detail.push(tr);
                    }
                    if m.is_open() && t.review_markups.contains(&m.id) {
                        detail.push("may be addressed".into());
                    }
                    hits.push(Hit {
                        issue: iss.name.clone(),
                        file: path.clone(),
                        page: m.sheet,
                        sheet: sheet.label(),
                        markup: Some(m.id),
                        text: if m.text.trim().is_empty() { m.kind.name().to_string() } else { m.text.replace('\n', " ") },
                        detail: detail.join(" \u{00B7} "),
                    });
                }
            }
        }
        let n = hits.len();
        if let Some(p) = self.project.as_mut() {
            p.search = Some((query, hits));
        }
        self.status = Some(format!("{n} result{} in the project", if n == 1 { "" } else { "s" }));
        self.invalidate();
    }

    /// Open a search result: its sheet, with the comment selected.
    pub(super) fn open_hit(&mut self, h: &Hit) {
        if !h.file.exists() {
            self.pending_error = Some(format!("That PDF isn't there any more:\n{}", h.file.display()));
            return;
        }
        self.pending_focus = h.markup.map(|id| (h.file.clone(), h.page, id));
        if self.doc.as_ref().is_some_and(|d| same_path(&d.path, &h.file)) {
            self.go_to_page(h.page as i64);
            self.apply_pending_focus();
        } else {
            self.open_at(h.file.clone(), h.page);
        }
    }

    /// After a file opens: select and show the comment a search led to.
    pub(super) fn apply_pending_focus(&mut self) {
        let Some((path, page, id)) = self.pending_focus.clone() else { return };
        if !self.doc.as_ref().is_some_and(|d| same_path(&d.path, &path)) {
            return;
        }
        self.pending_focus = None;
        if self.takeoff.markups.iter().any(|m| m.id == id) {
            self.markup_mode = true;
            self.go_to_markup(id, page);
        }
    }

    // ------------------------------------------------- tracking prompts

    pub(super) fn ask_due(&mut self, id: u64) {
        let cur = self.takeoff.markups.iter().find(|m| m.id == id).and_then(|m| m.due.clone()).unwrap_or_default();
        self.prompt = Some(Prompt {
            title: "Due date".into(),
            hint: "When this should be resolved (YYYY-MM-DD or MM/DD/YYYY; blank clears)".into(),
            text: cur,
            purpose: PromptFor::Due { id },
        });
        self.invalidate();
    }

    pub(super) fn ask_refno(&mut self, id: u64) {
        let cur = self.takeoff.markups.iter().find(|m| m.id == id).and_then(|m| m.refno.clone()).unwrap_or_default();
        self.prompt = Some(Prompt {
            title: "RFI / ASI number".into(),
            hint: "What this comment is tied to, e.g. RFI-012, ASI 3, Bulletin 4 (blank clears)".into(),
            text: cur,
            purpose: PromptFor::RefNo { id },
        });
        self.invalidate();
    }

    /// Set a due date; returns false (to ask again) if it can't be read.
    pub(super) fn set_due(&mut self, id: u64, text: &str) -> bool {
        let due = if text.trim().is_empty() {
            None
        } else {
            match crate::project::parse_date(text) {
                Some(d) => Some(d),
                None => return false,
            }
        };
        self.edit_markup(id, |m| m.due = due);
        true
    }

    pub(super) fn set_refno(&mut self, id: u64, text: &str) {
        let r = text.trim().to_string();
        self.edit_markup(id, |m| m.refno = (!r.is_empty()).then_some(r));
    }

    /// Change one markup with undo, and save.
    fn edit_markup(&mut self, id: u64, f: impl FnOnce(&mut Markup)) {
        let Some(before) = self.takeoff.markups.iter().find(|m| m.id == id).cloned() else { return };
        if let Some(m) = self.takeoff.markups.iter_mut().find(|m| m.id == id) {
            f(m);
            // Tracked: a comment with a due date or a reference is open.
            if m.status == crate::markup::Status::None && (m.due.is_some() || m.refno.is_some()) {
                m.status = crate::markup::Status::Open;
            }
        }
        self.undo.push(super::tools::Undo::MarkupModified(before));
        self.save_takeoff();
        self.invalidate();
    }
}
