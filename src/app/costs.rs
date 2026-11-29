//! Cost of change in the Project tab (build 3.6): for an issue, the
//! quantity and cost difference per group between the whole set as it
//! stood at an earlier issue (the one before, or any other) and as it
//! stands with this issue, from the takeoffs on each sheet version.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::tools::{item, MenuItem};
use super::App;
use crate::costdiff::{compare, set_totals, GroupDelta};
use crate::settings::same_path;
use crate::takeoff::Takeoff;

const CMD_BASE: usize = 300;

/// Cached comparison: (base issue, takeoff generation, groups).
pub type CostCache = std::cell::RefCell<HashMap<u64, (u64, u64, Vec<GroupDelta>)>>;

impl App {
    /// A copy of a drawing's takeoff: the open one, a parked tab's, or
    /// the file next to the PDF.
    pub(super) fn takeoff_snapshot(&self, pdf: &Path) -> Option<Takeoff> {
        if self.doc.as_ref().is_some_and(|d| same_path(&d.path, pdf)) {
            return Some(self.takeoff.clone());
        }
        for t in self.tabs.iter().flatten() {
            if t.doc.as_ref().is_some_and(|d| same_path(&d.path, pdf)) {
                return Some(t.takeoff.clone());
            }
        }
        let side = Takeoff::sidecar_path(pdf);
        Takeoff::load(&side).or_else(|| super::tools::local_dir().and_then(|d| Takeoff::load(&Takeoff::fallback_path(pdf, &d))))
    }

    /// The issue issue `id`'s cost of change is measured from.
    pub(super) fn cost_base(&self, id: u64) -> Option<u64> {
        let p = self.project.as_ref()?;
        p.cost_base.get(&id).copied().filter(|b| p.data.issue(*b).is_some()).or_else(|| p.data.previous(id).map(|i| i.id))
    }

    /// Per-group differences between the set at the base issue and at `id`.
    pub(super) fn cost_of_change(&self, id: u64) -> Option<Vec<GroupDelta>> {
        let p = self.project.as_ref()?;
        let base = self.cost_base(id)?;
        if let Some((b, g, rows)) = p.costs.borrow().get(&id) {
            if *b == base && *g == self.takeoff_gen {
                return Some(rows.clone());
            }
        }
        let folder = p.folder();
        let mut cache: HashMap<PathBuf, Option<Takeoff>> = HashMap::new();
        let mut totals = |sheets: Vec<crate::project::SheetRef>| {
            for s in &sheets {
                let path = folder.join(&s.file);
                cache.entry(path.clone()).or_insert_with(|| self.takeoff_snapshot(&path));
            }
            let list: Vec<(&Takeoff, u32)> = sheets.iter().filter_map(|s| cache.get(&folder.join(&s.file)).and_then(|t| t.as_ref()).map(|t| (t, s.page))).collect();
            set_totals(&list)
        };
        let a = totals(p.data.set_at(base));
        let b = totals(p.data.set_at(id));
        let rows = compare(&a, &b);
        p.costs.borrow_mut().insert(id, (base, self.takeoff_gen, rows.clone()));
        Some(rows)
    }

    pub(super) fn cost_base_items(&self, id: u64) -> Vec<MenuItem> {
        let Some(p) = &self.project else { return Vec::new() };
        let base = self.cost_base(id);
        p.data
            .issues
            .iter()
            .enumerate()
            .rev()
            .filter(|(_, i)| i.id != id)
            .map(|(k, i)| item(CMD_BASE + k, format!("Since {}  ({}, {})", i.name, i.phase.short(), i.date), Some(i.id) == base))
            .collect()
    }

    pub(super) fn cost_base_result(&mut self, id: u64, cmd: usize) {
        let Some(p) = self.project.as_mut() else { return };
        if let Some(i) = cmd.checked_sub(CMD_BASE).and_then(|k| p.data.issues.get(k)) {
            let b = i.id;
            p.cost_base.insert(id, b);
        }
        self.invalidate();
    }

    pub(super) fn export_cost_of_change(&mut self, id: u64, path: PathBuf) {
        let (Some(rows), Some(p)) = (self.cost_of_change(id), self.project.as_ref()) else { return };
        let name = |i: Option<u64>| i.and_then(|i| p.data.issue(i)).map(|i| i.name.clone()).unwrap_or_default();
        let (a, b) = (name(self.cost_base(id)), name(Some(id)));
        let title = format!("{} \u{2014} cost of change", p.data.name);
        match crate::costdiff::write_xlsx(&path, &title, &a, &b, &rows, self.settings.units_default) {
            Ok(()) => self.pending_info = Some(format!("Saved the cost of change from {a} to {b} ({} groups) to\n{}", rows.len(), path.display())),
            Err(e) => self.pending_error = Some(format!("Could not write {}:\n{e}", path.display())),
        }
    }
}
