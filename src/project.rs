//! Projects: a drawing set's history. A project is a small JSON file in the
//! project folder listing each issue of the drawings (DD set, 100% CD,
//! Bulletin 4, ...) with its date, phase and PDF files, and the sheets each
//! issue contains (number and title, read from the PDFs). Sheets are lined
//! up across issues by their number, which gives each issue's sheet
//! register: what was added, removed or renamed. Pure logic, testable.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::sheets::{natural_key, normalize};

/// Design / construction phase of an issue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Phase {
    Concept,
    SD,
    DD,
    #[default]
    CD,
    Permit,
    Bid,
    Bulletin,
    Asi,
    Addendum,
    Rfi,
    Other,
}

impl Phase {
    pub const ALL: [Phase; 11] =
        [Phase::Concept, Phase::SD, Phase::DD, Phase::CD, Phase::Permit, Phase::Bid, Phase::Bulletin, Phase::Asi, Phase::Addendum, Phase::Rfi, Phase::Other];
    pub fn name(self) -> &'static str {
        match self {
            Phase::Concept => "Concept",
            Phase::SD => "Schematic design (SD)",
            Phase::DD => "Design development (DD)",
            Phase::CD => "Construction documents (CD)",
            Phase::Permit => "Permit",
            Phase::Bid => "Bid / tender",
            Phase::Bulletin => "Bulletin",
            Phase::Asi => "ASI",
            Phase::Addendum => "Addendum",
            Phase::Rfi => "RFI response",
            Phase::Other => "Other",
        }
    }
    pub fn short(self) -> &'static str {
        match self {
            Phase::Concept => "Concept",
            Phase::SD => "SD",
            Phase::DD => "DD",
            Phase::CD => "CD",
            Phase::Permit => "Permit",
            Phase::Bid => "Bid",
            Phase::Bulletin => "Bulletin",
            Phase::Asi => "ASI",
            Phase::Addendum => "Addendum",
            Phase::Rfi => "RFI",
            Phase::Other => "Other",
        }
    }
}

/// How an issue was sent out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum IssueKind {
    /// A full compiled set: Bid Set, Permit Set, Construction Set, 100% CD.
    #[default]
    Set,
    /// Changed sheets only, before 100% CD.
    Delta,
    /// Changed sheets only, after 100% CD (RFIs, field conditions).
    Addendum,
}

impl IssueKind {
    pub fn name(self) -> &'static str {
        match self {
            IssueKind::Set => "Set",
            IssueKind::Delta => "Delta",
            IssueKind::Addendum => "Addendum",
        }
    }
}

/// Where a sheet's number was found on the first pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum NumSource {
    #[default]
    Unknown,
    /// The PDF's bookmarks or page labels.
    Bookmark,
    /// The file name of a one-sheet PDF.
    FileName,
    /// Printed in the title block.
    TitleBlock,
    /// Typed by the user.
    Typed,
}

impl NumSource {
    pub fn name(self) -> &'static str {
        match self {
            NumSource::Unknown => "",
            NumSource::Bookmark => "from the bookmarks",
            NumSource::FileName => "from the file name",
            NumSource::TitleBlock => "from the title block",
            NumSource::Typed => "typed",
        }
    }
}

/// One sheet of an issue: where it is and what it's called.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetRef {
    /// PDF file, relative to the project folder when inside it.
    pub file: PathBuf,
    /// 0-based page in that file.
    pub page: u32,
    #[serde(default)]
    pub number: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    /// Number and title set by hand (kept when the issue is read again).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub manual: bool,
    /// Not a drawing sheet (cover letter, transmittal): left out.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skip: bool,
    /// Where the number came from.
    #[serde(default)]
    pub from: NumSource,
}

impl SheetRef {
    /// Matching key: the normalized sheet number, else file + page.
    pub fn key(&self) -> String {
        match &self.number {
            Some(n) => normalize(n),
            None => format!("{}#{}", self.file.display(), self.page + 1),
        }
    }
    pub fn label(&self) -> String {
        match (&self.number, &self.title) {
            (Some(n), Some(t)) => format!("{n}  {t}"),
            (Some(n), None) => n.clone(),
            (None, Some(t)) => format!("{} p{}  {t}", file_name(&self.file), self.page + 1),
            (None, None) => format!("{} p{}", file_name(&self.file), self.page + 1),
        }
    }
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Issue {
    pub id: u64,
    pub name: String,
    /// "YYYY-MM-DD".
    pub date: String,
    pub phase: Phase,
    pub files: Vec<PathBuf>,
    /// Sheets read from the files (empty until read).
    #[serde(default)]
    pub sheets: Vec<SheetRef>,
    /// Drawing changes against the issue before (filled in the background).
    #[serde(default)]
    pub report: Option<IssueReport>,
    /// Set, Delta or Addendum (older projects: a Set, or partial by phase).
    #[serde(default)]
    pub kind: IssueKind,
    /// Delta / addendum number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub number: Option<u32>,
    /// Issue number in the project's sequence ("Issue #003").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u32>,
    /// Percent complete of the drawings (0-100).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<u32>,
    /// The project subfolder this issue was read from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
}

impl Issue {
    /// Only replaces the sheets it contains (deltas, addenda, bulletins,
    /// ASIs, RFI responses); missing sheets aren't "removed".
    pub fn partial(&self) -> bool {
        self.kind != IssueKind::Set || matches!(self.phase, Phase::Bulletin | Phase::Asi | Phase::Addendum | Phase::Rfi)
    }

    /// The sheets that take part (pages left out excluded).
    pub fn used(&self) -> impl Iterator<Item = &SheetRef> {
        self.sheets.iter().filter(|s| !s.skip)
    }

    /// "Δ12", "Add. 2", or the phase for a set.
    pub fn short_kind(&self) -> String {
        match (self.kind, self.number) {
            (IssueKind::Delta, Some(n)) => format!("\u{0394}{n}"),
            (IssueKind::Addendum, Some(n)) => format!("Add. {n}"),
            (IssueKind::Set, _) => match self.percent {
                Some(p) => format!("{} {p}%", self.phase.short()),
                None => self.phase.short().to_string(),
            },
            (k, None) => k.name().to_string(),
        }
    }

    /// Sheet numbers used by more than one page of this issue.
    pub fn duplicates(&self) -> Vec<String> {
        let mut seen: Vec<String> = Vec::new();
        let mut dup: Vec<String> = Vec::new();
        for s in self.used() {
            if let Some(n) = s.number.as_deref().map(normalize) {
                if seen.contains(&n) {
                    if !dup.contains(&n) {
                        dup.push(n);
                    }
                } else {
                    seen.push(n);
                }
            }
        }
        dup
    }

    /// Pages with no sheet number (and not left out).
    pub fn unnumbered(&self) -> usize {
        self.used().filter(|s| s.number.is_none()).count()
    }

    /// Take freshly read sheets, keeping what was set by hand on the same
    /// page (file + page).
    pub fn merge_read(&mut self, fresh: Vec<SheetRef>) {
        let old = std::mem::take(&mut self.sheets);
        self.sheets = fresh
            .into_iter()
            .map(|mut s| {
                if let Some(o) = old.iter().find(|o| o.file == s.file && o.page == s.page && (o.manual || o.skip)) {
                    if o.manual {
                        s.number = o.number.clone();
                        s.title = o.title.clone();
                        s.manual = true;
                    }
                    s.skip = o.skip;
                }
                s
            })
            .collect();
    }
}

/// A changed area on a sheet, in page units (1/96 in) of the new sheet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChangeBox {
    pub rect: [f32; 4],
    pub added: u32,
    pub removed: u32,
    /// Inside a revision cloud (`None`: the sheet has no clouds).
    #[serde(default)]
    pub clouded: Option<bool>,
    /// At the same spot on most sheets of the issue: the title block's
    /// date or revision field, not a design change.
    #[serde(default)]
    pub title_block: bool,
}

impl ChangeBox {
    /// A design change outside every cloud.
    pub fn unclouded(&self) -> bool {
        !self.title_block && self.clouded != Some(true)
    }
}

/// One sheet compared with its version in the issue before.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SheetDiff {
    pub new: SheetRef,
    pub old: SheetRef,
    /// The old sheet moved by this much (page units, 1/96 in) lines up
    /// with the new one.
    pub shift: (f32, f32),
    pub changes: Vec<ChangeBox>,
    /// Revision clouds on the new sheet.
    #[serde(default)]
    pub clouds: Vec<crate::clouds::Cloud>,
    /// Clouds new in this issue with no change inside.
    #[serde(default)]
    pub empty_clouds: Vec<[f32; 4]>,
    /// Takeoffs and markups carried onto this sheet from its old version.
    #[serde(default)]
    pub carried: crate::carry::CarryCount,
}

impl SheetDiff {
    /// Design changes (title block fields left out).
    pub fn design_changes(&self) -> impl Iterator<Item = &ChangeBox> {
        self.changes.iter().filter(|c| !c.title_block)
    }
    /// Delta numbers of the clouds on this sheet.
    pub fn deltas(&self) -> Vec<String> {
        let mut v: Vec<String> = self.clouds.iter().filter_map(|c| c.tag.clone()).collect();
        v.sort();
        v.dedup();
        v
    }
}

/// Every matched sheet of an issue compared with the issue before.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct IssueReport {
    /// The issue it was compared against.
    pub against: u64,
    pub sheets: Vec<SheetDiff>,
    /// Sheets that couldn't be compared, with the reason.
    #[serde(default)]
    pub failed: Vec<(String, String)>,
}

impl IssueReport {
    /// Everything carried forward onto this issue's sheets.
    pub fn carried(&self) -> crate::carry::CarryCount {
        let mut n = crate::carry::CarryCount::default();
        for s in &self.sheets {
            n.add(s.carried);
        }
        n
    }
}

impl IssueReport {
    /// Sheets with a design change or an empty cloud.
    pub fn changed(&self) -> impl Iterator<Item = &SheetDiff> {
        self.sheets.iter().filter(|s| s.design_changes().next().is_some() || !s.empty_clouds.is_empty())
    }
    pub fn change_count(&self) -> usize {
        self.sheets.iter().map(|s| s.design_changes().count()).sum()
    }
    /// The architect clouds changes in this issue (some sheet has clouds).
    pub fn uses_clouds(&self) -> bool {
        self.sheets.iter().any(|s| !s.clouds.is_empty())
    }
    pub fn unclouded(&self) -> usize {
        self.sheets.iter().flat_map(|s| &s.changes).filter(|c| c.unclouded()).count()
    }
    pub fn empty_clouds(&self) -> usize {
        self.sheets.iter().map(|s| s.empty_clouds.len()).sum()
    }
    /// Mark changes at the same spot on most sheets as title block fields.
    pub fn mark_title_blocks(&mut self) {
        let rects: Vec<Vec<[f32; 4]>> = self.sheets.iter().map(|s| s.changes.iter().map(|c| c.rect).collect()).collect();
        for (s, flags) in self.sheets.iter_mut().zip(crate::clouds::repeated(&rects)) {
            for (c, f) in s.changes.iter_mut().zip(flags) {
                c.title_block = f;
            }
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub name: String,
    pub issues: Vec<Issue>,
    #[serde(default)]
    pub next_id: u64,
    /// Version of the sheet-number reading the issues were read with;
    /// older projects are read again when opened.
    #[serde(default)]
    pub reader: u32,
    /// Sheet titles set by hand: they carry to every later version of the
    /// sheet until changed again. (sheet key, title, from date)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub renames: Vec<(String, String, String)>,
}

/// Bump when sheet numbers are read better, so projects re-read.
pub const READER: u32 = 2;

/// What happened to a sheet in an issue, compared with the issue before.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Added(SheetRef),
    Removed(SheetRef),
    /// Same number, new title.
    Renamed { old: SheetRef, new: SheetRef },
    Same(SheetRef),
}

impl Change {
    pub fn sheet(&self) -> &SheetRef {
        match self {
            Change::Added(s) | Change::Removed(s) | Change::Same(s) => s,
            Change::Renamed { new, .. } => new,
        }
    }
}

impl Project {
    pub const EXT: &'static str = "redbeam-project.json";

    pub fn new(name: &str) -> Project {
        Project { name: name.to_string(), issues: Vec::new(), next_id: 0, reader: READER, renames: Vec::new() }
    }

    pub fn load(path: &Path) -> Result<Project, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        serde_json::from_str(&text).map_err(|e| format!("{} isn't a Red-Beam project: {e}", path.display()))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let tmp = path.with_extension("json.tmp");
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, path).map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    /// Add an issue; files under `folder` are stored relative to it.
    pub fn add_issue(&mut self, folder: &Path, name: &str, date: &str, phase: Phase, files: Vec<PathBuf>) -> u64 {
        self.next_id += 1;
        let files = files.into_iter().map(|f| f.strip_prefix(folder).map(Path::to_path_buf).unwrap_or(f)).collect();
        self.issues.push(Issue {
            id: self.next_id,
            name: name.to_string(),
            date: date.to_string(),
            phase,
            files,
            sheets: Vec::new(),
            report: None,
            kind: IssueKind::Set,
            number: None,
            seq: None,
            percent: None,
            folder: None,
        });
        self.sort();
        self.next_id
    }

    /// Add a delta or addendum (or a set) with its number.
    pub fn add_issue_kind(&mut self, folder: &Path, name: &str, date: &str, phase: Phase, kind: IssueKind, files: Vec<PathBuf>) -> u64 {
        let number = (kind != IssueKind::Set).then(|| self.next_number(kind));
        let id = self.add_issue(folder, name, date, phase, files);
        if let Some(i) = self.issues.iter_mut().find(|i| i.id == id) {
            i.kind = kind;
            i.number = number;
        }
        id
    }

    /// Remember a title typed for sheet `number` in an issue dated `date`,
    /// and give it to that sheet's later versions (unless set by hand there).
    pub fn rename(&mut self, number: &str, title: &str, date: &str) {
        let key = normalize(number);
        self.renames.retain(|(k, _, d)| !(k == &key && d == date));
        self.renames.push((key, title.to_string(), date.to_string()));
        self.apply_renames();
    }

    /// Give every sheet the newest title typed for it on or before its
    /// issue's date (pages numbered or titled by hand keep theirs).
    pub fn apply_renames(&mut self) {
        if self.renames.is_empty() {
            return;
        }
        let renames = self.renames.clone();
        for iss in &mut self.issues {
            for s in iss.sheets.iter_mut().filter(|s| !s.manual) {
                let Some(key) = s.number.as_deref().map(normalize) else { continue };
                let best = renames.iter().filter(|(k, _, d)| *k == key && d.as_str() <= iss.date.as_str()).max_by(|a, b| a.2.cmp(&b.2));
                if let Some((_, t, _)) = best {
                    s.title = Some(t.clone());
                }
            }
        }
    }

    /// The next delta / addendum number.
    pub fn next_number(&self, kind: IssueKind) -> u32 {
        self.issues.iter().filter(|i| i.kind == kind).filter_map(|i| i.number).max().unwrap_or(0) + 1
    }

    /// Issues oldest first (by date, then the order they were added).
    pub fn sort(&mut self) {
        self.issues.sort_by(|a, b| (&a.date, a.id).cmp(&(&b.date, b.id)));
    }

    pub fn issue(&self, id: u64) -> Option<&Issue> {
        self.issues.iter().find(|i| i.id == id)
    }

    /// The issue before `id` (by date), if any.
    pub fn previous(&self, id: u64) -> Option<&Issue> {
        let i = self.issues.iter().position(|x| x.id == id)?;
        i.checked_sub(1).map(|j| &self.issues[j])
    }

    /// Sheet register of issue `id` against the one before it. An issue
    /// that is a partial set (bulletin, ASI, addendum, RFI) only reports
    /// the sheets it contains: missing ones aren't "removed".
    pub fn register(&self, id: u64) -> Vec<Change> {
        let Some(cur) = self.issue(id) else { return Vec::new() };
        let partial = cur.partial();
        let prev = self.current_set_before(id);
        let mut out = Vec::new();
        for s in cur.used() {
            match prev.iter().find(|p| p.key() == s.key()) {
                None => out.push(Change::Added(s.clone())),
                Some(p) if p.title.as_deref().map(str::to_lowercase) != s.title.as_deref().map(str::to_lowercase) && s.title.is_some() => {
                    out.push(Change::Renamed { old: p.clone(), new: s.clone() })
                }
                Some(_) => out.push(Change::Same(s.clone())),
            }
        }
        if !partial {
            for p in &prev {
                if !cur.used().any(|s| s.key() == p.key()) {
                    out.push(Change::Removed(p.clone()));
                }
            }
        }
        out.sort_by_key(|a| natural_key(&a.sheet().label()));
        out
    }

    /// Sheets of issue `id` that were in the set before it, as (old, new)
    /// pairs, in register order: what the issue report compares.
    pub fn matched_pairs(&self, id: u64) -> Vec<(SheetRef, SheetRef)> {
        let prev = self.current_set_before(id);
        self.register(id)
            .into_iter()
            .filter_map(|c| match c {
                Change::Same(new) => prev.iter().find(|p| p.key() == new.key()).map(|old| (old.clone(), new)),
                Change::Renamed { old, new } => Some((old, new)),
                _ => None,
            })
            .collect()
    }

    /// The whole set as it stands with issue `id` (its sheets replacing or
    /// joining the ones before, as in `current_set_before`).
    pub fn set_at(&self, id: u64) -> Vec<SheetRef> {
        match self.issues.iter().position(|i| i.id == id) {
            Some(k) if k + 1 < self.issues.len() => self.current_set_before(self.issues[k + 1].id),
            Some(_) => self.current_set_before(u64::MAX),
            None => Vec::new(),
        }
    }

    /// The current version of every sheet just before issue `id`: later
    /// issues replace earlier sheets with the same number; a full set
    /// drops sheets it doesn't contain.
    pub fn current_set_before(&self, id: u64) -> Vec<SheetRef> {
        let mut set: Vec<SheetRef> = Vec::new();
        for iss in &self.issues {
            if iss.id == id {
                break;
            }
            if !iss.partial() {
                set.clear();
            }
            for s in iss.used() {
                set.retain(|x| x.key() != s.key());
                set.push(s.clone());
            }
        }
        set
    }

    /// Every version of a sheet (by number) across the issues, oldest
    /// first: (issue, sheet).
    pub fn history(&self, number: &str) -> Vec<(&Issue, &SheetRef)> {
        let key = normalize(number);
        self.issues.iter().flat_map(|i| i.used().filter(|s| s.number.as_deref().map(normalize) == Some(key.clone())).map(move |s| (i, s))).collect()
    }
}

/// The phase an issue's name suggests ("Bulletin 4" -> Bulletin).
pub fn guess_phase(name: &str) -> Phase {
    let n = name.to_lowercase();
    let has = |w: &str| n.split(|c: char| !c.is_alphanumeric()).any(|t| t == w);
    if n.contains("bulletin") {
        Phase::Bulletin
    } else if has("asi") {
        Phase::Asi
    } else if n.contains("addend") {
        Phase::Addendum
    } else if has("rfi") {
        Phase::Rfi
    } else if n.contains("permit") {
        Phase::Permit
    } else if has("bid") || n.contains("tender") {
        Phase::Bid
    } else if has("dd") || n.contains("design development") {
        Phase::DD
    } else if has("sd") || n.contains("schematic") {
        Phase::SD
    } else if n.contains("concept") {
        Phase::Concept
    } else {
        Phase::CD
    }
}

/// What an issue folder's name says, by the project's convention:
/// `Issue #003 - DD - 050 - 230315 (Delta - 04)` (issue number, design
/// level, percent complete, date YYMMDD, delta). Windows doesn't allow
/// "|" in names, so any of | - _ , separate the parts; missing parts stay
/// empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FolderIssue {
    pub seq: Option<u32>,
    pub phase: Option<Phase>,
    pub percent: Option<u32>,
    /// "YYYY-MM-DD".
    pub date: Option<String>,
    pub kind: IssueKind,
    pub number: Option<u32>,
}

pub fn parse_issue_folder(name: &str) -> FolderIssue {
    let mut f = FolderIssue::default();
    let up = name.to_uppercase();
    // Words and numbers, whatever separates them.
    let toks: Vec<&str> = up.split(|c: char| !c.is_ascii_alphanumeric() && c != '%').filter(|t| !t.is_empty()).collect();
    let num = |t: &str| t.trim_end_matches('%').parse::<u32>().ok();
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        let next = toks.get(i + 1).copied();
        match t {
            "ISSUE" | "ISS" => {
                if let Some(n) = next.and_then(num) {
                    f.seq = Some(n);
                    i += 1;
                }
            }
            "DELTA" | "DLT" | "REV" => {
                f.kind = IssueKind::Delta;
                if let Some(n) = next.and_then(num) {
                    f.number = Some(n);
                    i += 1;
                }
            }
            "ADDENDUM" | "ADD" | "ADDM" => {
                f.kind = IssueKind::Addendum;
                if let Some(n) = next.and_then(num) {
                    f.number = Some(n);
                    i += 1;
                }
            }
            _ => {
                let phase = match t {
                    "CN" | "CON" | "CONCEPT" | "CONCEPTUAL" | "PD" => Some(Phase::Concept),
                    "SD" => Some(Phase::SD),
                    "DD" => Some(Phase::DD),
                    "CD" => Some(Phase::CD),
                    "PERMIT" | "PMT" => Some(Phase::Permit),
                    "BID" => Some(Phase::Bid),
                    _ => None,
                };
                if let Some(ph) = phase {
                    f.phase = Some(ph);
                    // The percent right after the level: "DD - 050".
                    if let Some(n) = next.and_then(num).filter(|n| *n <= 100 && next.is_some_and(|t| t.len() <= 3 || t.ends_with('%'))) {
                        f.percent = Some(n);
                        i += 1;
                    }
                } else if f.date.is_none() && t.len() == 6 && t.chars().all(|c| c.is_ascii_digit()) {
                    // YYMMDD
                    let (y, m, d) = (&t[0..2], &t[2..4], &t[4..6]);
                    f.date = parse_date(&format!("20{y}-{m}-{d}"));
                } else if f.date.is_none() && t.len() == 8 && t.chars().all(|c| c.is_ascii_digit()) {
                    // YYYYMMDD
                    f.date = parse_date(&format!("{}-{}-{}", &t[0..4], &t[4..6], &t[6..8]));
                }
            }
        }
        i += 1;
    }
    f
}

/// Today's date as "YYYY-MM-DD" (UTC).
pub fn today() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    crate::markup::date(secs)
}

/// Accept "2026-11-29", "2026-11-9", "11/29/2026" or "11/29/26".
pub fn parse_date(s: &str) -> Option<String> {
    let s = s.trim();
    let nums: Vec<u32> = s.split(['-', '/', '.']).map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
    let (y, m, d) = match (nums.as_slice(), s.contains('-')) {
        ([y, m, d], true) if *y > 31 => (*y, *m, *d),
        ([m, d, y], false) => (if *y < 100 { 2000 + *y } else { *y }, *m, *d),
        _ => return None,
    };
    ((1..=12).contains(&m) && (1..=31).contains(&d) && (1900..2200).contains(&y)).then(|| format!("{y:04}-{m:02}-{d:02}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(n: &str, t: &str) -> SheetRef {
        SheetRef { file: "set.pdf".into(), page: 0, number: Some(n.into()), title: Some(t.into()), manual: false, skip: false, from: NumSource::Unknown }
    }

    #[test]
    fn registers_across_issues() {
        let mut p = Project::new("Tower");
        let dd = p.add_issue(Path::new("C:/Jobs/Tower"), "DD set", "2026-03-01", Phase::DD, vec!["C:/Jobs/Tower/DD/set.pdf".into()]);
        p.issues.iter_mut().find(|i| i.id == dd).unwrap().sheets = vec![sheet("A-101", "First Floor Plan"), sheet("A-102", "Second Floor Plan"), sheet("A-501", "Details")];
        let cd = p.add_issue(Path::new("C:/Jobs/Tower"), "100% CD", "2026-06-15", Phase::CD, vec![]);
        p.issues.iter_mut().find(|i| i.id == cd).unwrap().sheets =
            vec![sheet("A101", "First Floor Plan"), sheet("A-102", "Level 2 Plan"), sheet("A-103", "Roof Plan")];
        assert_eq!(p.issue(dd).unwrap().files, vec![PathBuf::from("DD/set.pdf")], "stored relative to the project");
        let r = p.register(cd);
        let kinds: Vec<String> = r
            .iter()
            .map(|c| match c {
                Change::Added(s) => format!("+{}", s.number.clone().unwrap()),
                Change::Removed(s) => format!("-{}", s.number.clone().unwrap()),
                Change::Renamed { new, .. } => format!("~{}", new.number.clone().unwrap()),
                Change::Same(s) => format!("={}", s.number.clone().unwrap()),
            })
            .collect();
        assert_eq!(kinds, vec!["=A101", "~A-102", "+A-103", "-A-501"]);
        // A bulletin replaces only its sheets; nothing is "removed".
        let b = p.add_issue(Path::new("C:/Jobs/Tower"), "Bulletin 1", "2026-07-01", Phase::Bulletin, vec![]);
        p.issues.iter_mut().find(|i| i.id == b).unwrap().sheets = vec![sheet("A-103", "Roof Plan")];
        let r = p.register(b);
        assert_eq!(r.len(), 1);
        assert!(matches!(r[0], Change::Same(_)));
        // History of a sheet, oldest first; issues kept in date order.
        assert_eq!(p.history("a-103").len(), 2);
        let early = p.add_issue(Path::new("C:/Jobs/Tower"), "SD", "2026-01-10", Phase::SD, vec![]);
        assert_eq!(p.issues[0].id, early);
        assert!(p.previous(early).is_none());
    }

    #[test]
    fn dates() {
        assert_eq!(parse_date("2026-11-9").as_deref(), Some("2026-11-09"));
        assert_eq!(parse_date("11/29/2026").as_deref(), Some("2026-11-29"));
        assert_eq!(parse_date("11/29/26").as_deref(), Some("2026-11-29"));
        assert_eq!(parse_date("13/01/2026"), None);
        assert_eq!(parse_date("soon"), None);
        assert_eq!(today().len(), 10);
    }

    #[test]
    fn matched_pairs_follow_the_current_set() {
        let mut p = Project::new("Job");
        let f = Path::new("C:/job");
        let sh = |file: &str, page: u32, n: &str, t: &str| SheetRef { file: file.into(), page, number: Some(n.into()), title: Some(t.into()), manual: false, skip: false, from: NumSource::Unknown };
        let dd = p.add_issue(f, "DD", "2026-01-01", Phase::DD, vec![]);
        let b1 = p.add_issue(f, "Bulletin 1", "2026-02-01", Phase::Bulletin, vec![]);
        let cd = p.add_issue(f, "CD", "2026-03-01", Phase::CD, vec![]);
        p.issues.iter_mut().find(|i| i.id == dd).unwrap().sheets = vec![sh("dd.pdf", 0, "A-101", "Plan"), sh("dd.pdf", 1, "A-201", "Elevations")];
        p.issues.iter_mut().find(|i| i.id == b1).unwrap().sheets = vec![sh("b1.pdf", 0, "A-101", "Plan")];
        p.issues.iter_mut().find(|i| i.id == cd).unwrap().sheets = vec![sh("cd.pdf", 0, "A-101", "Plan"), sh("cd.pdf", 1, "A-201", "Elevations"), sh("cd.pdf", 2, "A-301", "Sections")];
        // The CD set's A-101 compares against the bulletin's, A-201 against the DD's.
        let pairs = p.matched_pairs(cd);
        assert_eq!(pairs.len(), 2);
        assert_eq!(pairs[0].0.file, PathBuf::from("b1.pdf"));
        assert_eq!(pairs[1].0.file, PathBuf::from("dd.pdf"));
        assert!(p.matched_pairs(dd).is_empty());
    }

    #[test]
    fn kinds_numbers_and_manual_sheets() {
        let mut p = Project::new("Job");
        let f = Path::new("C:/job");
        let bid = p.add_issue_kind(f, "Bid Set", "2022-11-10", Phase::Bid, IssueKind::Set, vec![]);
        let d1 = p.add_issue_kind(f, "Delta 1", "2022-11-28", Phase::Other, IssueKind::Delta, vec![]);
        let d2 = p.add_issue_kind(f, "Delta 2", "2023-01-25", Phase::Other, IssueKind::Delta, vec![]);
        let a1 = p.add_issue_kind(f, "Addendum 1", "2024-06-01", Phase::Other, IssueKind::Addendum, vec![]);
        assert_eq!(p.issue(d2).unwrap().number, Some(2));
        assert_eq!(p.issue(a1).unwrap().number, Some(1));
        assert_eq!(p.next_number(IssueKind::Delta), 3);
        assert!(p.issue(d1).unwrap().partial() && !p.issue(bid).unwrap().partial());
        assert_eq!(p.issue(d2).unwrap().short_kind(), "\u{0394}2");
        let sh = |page: u32, n: Option<&str>| SheetRef { file: "d1.pdf".into(), page, number: n.map(String::from), title: None, manual: false, skip: false, from: NumSource::Unknown };
        // A delta read with an unnumbered cover page and a duplicate.
        let iss = p.issues.iter_mut().find(|i| i.id == d1).unwrap();
        iss.sheets = vec![sh(0, None), sh(1, Some("A-101")), sh(2, Some("A-101"))];
        assert_eq!(iss.unnumbered(), 1);
        assert_eq!(iss.duplicates(), vec!["A101".to_string()]);
        // By hand: page 0 is a cover letter, page 2 is really A-102.
        iss.sheets[0].skip = true;
        iss.sheets[2].number = Some("A-102".into());
        iss.sheets[2].manual = true;
        assert_eq!((iss.unnumbered(), iss.duplicates().len()), (0, 0));
        // Reading the PDFs again keeps both choices.
        iss.merge_read(vec![sh(0, None), sh(1, Some("A-101")), sh(2, Some("A-101"))]);
        assert!(iss.sheets[0].skip);
        assert_eq!(iss.sheets[2].number.as_deref(), Some("A-102"));
        // Left-out pages don't count in the register.
        assert_eq!(p.register(d1).len(), 2);
    }

    #[test]
    fn issue_folder_names() {
        let f = parse_issue_folder("Issue #003 - DD - 050 - 230315 (Delta - 04)");
        assert_eq!(f, FolderIssue { seq: Some(3), phase: Some(Phase::DD), percent: Some(50), date: Some("2023-03-15".into()), kind: IssueKind::Delta, number: Some(4) });
        let f = parse_issue_folder("Issue #001_SD_100_221110");
        assert_eq!((f.seq, f.phase, f.percent, f.date.as_deref(), f.kind), (Some(1), Some(Phase::SD), Some(100), Some("2022-11-10"), IssueKind::Set));
        let f = parse_issue_folder("Issue #012, CD - 100, 240117");
        assert_eq!((f.phase, f.percent, f.kind, f.number), (Some(Phase::CD), Some(100), IssueKind::Set, None));
        let f = parse_issue_folder("Issue #020 - CD - 100 - 240610 (Addendum - 02)");
        assert_eq!((f.kind, f.number), (IssueKind::Addendum, Some(2)));
        // Not the convention: nothing invented.
        assert_eq!(parse_issue_folder("Drawings from architect"), FolderIssue::default());
        assert_eq!(parse_issue_folder("Bid Set from architect").phase, Some(Phase::Bid));
    }

    #[test]
    fn renames_carry_forward() {
        let mut p = Project::new("Job");
        let f = Path::new("C:/job");
        let a = p.add_issue(f, "SD", "2023-01-01", Phase::SD, vec![]);
        let b = p.add_issue(f, "DD", "2023-05-01", Phase::DD, vec![]);
        let c = p.add_issue(f, "CD", "2023-09-01", Phase::CD, vec![]);
        let sh = |t: &str| SheetRef { file: "x.pdf".into(), page: 0, number: Some("A-101".into()), title: Some(t.into()), manual: false, skip: false, from: NumSource::Bookmark };
        for (id, t) in [(a, "PLAN"), (b, "PLAN"), (c, "PLAN")] {
            p.issues.iter_mut().find(|i| i.id == id).unwrap().sheets = vec![sh(t)];
        }
        // Renamed in DD: DD and CD take it, SD keeps its own.
        p.rename("A-101", "Level 1 Floor Plan", "2023-05-01");
        let title = |p: &Project, id: u64| p.issue(id).unwrap().sheets[0].title.clone().unwrap();
        assert_eq!((title(&p, a), title(&p, b), title(&p, c)), ("PLAN".to_string(), "Level 1 Floor Plan".to_string(), "Level 1 Floor Plan".to_string()));
        // Renamed again in CD: from then on.
        p.rename("A101", "Level 1 Plan - Overall", "2023-09-01");
        assert_eq!((title(&p, b), title(&p, c)), ("Level 1 Floor Plan".to_string(), "Level 1 Plan - Overall".to_string()));
    }

    #[test]
    fn phases_from_names() {
        assert_eq!(guess_phase("Bulletin 4"), Phase::Bulletin);
        assert_eq!(guess_phase("ASI-012"), Phase::Asi);
        assert_eq!(guess_phase("DD Set"), Phase::DD);
        assert_eq!(guess_phase("100% CD"), Phase::CD);
        assert_eq!(guess_phase("Issued for Permit"), Phase::Permit);
        assert_eq!(guess_phase("Addendum 2"), Phase::Addendum);
        assert_eq!(guess_phase("Basis"), Phase::CD);
    }
}
