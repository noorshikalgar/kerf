//! What the user has read. A mark belongs to a file's exact contents (blob ids), so it stays
//! through a restart, a refresh or a changed base name, and turns into "changed since you read
//! it" the moment the file does. Kept in `reviewed.json` beside the settings.

use super::app::Kerf;
use super::state;
use crate::git::Change;
use git2::Oid;
use gpui::Context;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Marks kept per repository; the oldest go first.
const MAX_MARKS: usize = 5000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mark {
    pub path: String,
    /// Contents on each side when it was read (`None`: the file did not exist there).
    pub old: Option<String>,
    pub new: Option<String>,
    /// The two names compared, to tell "changed since" from "another comparison".
    pub base: String,
    pub compare: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Marks {
    pub files: Vec<Mark>,
    /// Commits read one by one.
    pub commits: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Read {
    Done,
    /// Read before, but the file changed. Holds the contents that were read.
    Stale(Option<Oid>),
}

impl Marks {
    fn mark(change: &Change, base: &str, compare: &str) -> Mark {
        Mark {
            path: change.path.clone(),
            old: change.old_oid.map(|o| o.to_string()),
            new: change.new_oid.map(|o| o.to_string()),
            base: base.into(),
            compare: compare.into(),
        }
    }

    fn same_contents(m: &Mark, k: &Mark) -> bool {
        m.path == k.path && m.old == k.old && m.new == k.new
    }

    fn same_place(m: &Mark, k: &Mark) -> bool {
        m.path == k.path && m.base == k.base && m.compare == k.compare
    }

    /// How each changed file stands. Files never read are not in the map.
    pub fn index(&self, changes: &[Change], base: &str, compare: &str) -> HashMap<String, Read> {
        let mut by_path: HashMap<&str, Vec<&Mark>> = HashMap::new();
        for m in &self.files {
            by_path.entry(m.path.as_str()).or_default().push(m);
        }
        let mut out = HashMap::new();
        for c in changes {
            let Some(marks) = by_path.get(c.path.as_str()) else { continue };
            let now = Self::mark(c, base, compare);
            if marks.iter().any(|m| Self::same_contents(m, &now)) {
                out.insert(c.path.clone(), Read::Done);
            } else if let Some(m) = marks.iter().rev().find(|m| Self::same_place(m, &now)) {
                let read = m.new.as_deref().and_then(|s| Oid::from_str(s).ok());
                out.insert(c.path.clone(), Read::Stale(read));
            }
        }
        out
    }

    pub fn set(&mut self, change: &Change, base: &str, compare: &str, done: bool) {
        let k = Self::mark(change, base, compare);
        if done {
            self.files.retain(|m| !Self::same_place(m, &k) && !Self::same_contents(m, &k));
            self.files.push(k);
            let extra = self.files.len().saturating_sub(MAX_MARKS);
            self.files.drain(..extra);
        } else {
            self.files.retain(|m| !Self::same_contents(m, &k) && !Self::same_place(m, &k));
        }
    }
}

type File = HashMap<String, Marks>;

fn load_file() -> File {
    if cfg!(test) {
        return File::default();
    }
    state::file("reviewed.json")
        .and_then(|f| std::fs::read(f).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

pub fn load(repo: &str) -> Marks {
    load_file().remove(repo).unwrap_or_default()
}

/// Reads the file again first, so a second window's marks on other repositories are kept, and
/// swaps it in whole, so a crash never leaves half a file.
pub fn save(repo: &str, marks: &Marks) {
    if cfg!(test) {
        return;
    }
    let Some(f) = state::file("reviewed.json") else { return };
    let mut all = load_file();
    all.insert(repo.to_string(), marks.clone());
    let Ok(json) = serde_json::to_vec(&all) else { return };
    if let Some(dir) = f.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = f.with_extension("json.new");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(tmp, f);
    }
}

/// One step of `u`.
pub struct Undo {
    pub path: String,
    pub before: Marks,
}

impl Kerf {
    fn repo_key(&self) -> String {
        self.repo_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default()
    }

    pub fn load_marks(&mut self) {
        self.marks = load(&self.repo_key());
        self.undo.clear();
        self.index_marks();
    }

    /// Call after the range or the marks changed.
    pub fn index_marks(&mut self) {
        let (Some(b), Some(c)) = (self.base.clone(), self.compare.clone()) else {
            self.read = HashMap::new();
            return;
        };
        let Some(d) = self.range_data().cloned() else {
            self.read = HashMap::new();
            return;
        };
        self.read = self.marks.index(&d.changes, &b, &c);
        // The start page counts the branch, not the work in between.
        if self.on_work() {
            return;
        }
        let p = self.progress();
        self.persisted.progress.insert(self.repo_key(), p);
        self.persisted.save();
    }

    pub fn is_read(&self, path: &str) -> bool {
        self.read.get(path) == Some(&Read::Done)
    }

    /// (files reviewed, files to review). Generated files do not count.
    pub fn progress(&self) -> (usize, usize) {
        let Some(d) = self.range_data() else { return (0, 0) };
        let to_read = d.changes.iter().filter(|c| !c.is_generated());
        to_read.fold((0, 0), |(done, n), c| (done + usize::from(self.is_read(&c.path)), n + 1))
    }

    fn write_marks(&mut self) {
        save(&self.repo_key(), &self.marks);
        self.index_marks();
        self.rebuild_rows();
    }

    /// `x`: this file (or commit) is read; go on to the next one that is not.
    pub fn toggle_read(&mut self, path: Option<String>, go_on: bool, cx: &mut Context<Self>) {
        if self.view_commit.is_some() || (path.is_none() && self.pane == super::app::Pane::Commits) {
            return self.toggle_commit_read(cx);
        }
        let path = path.or_else(|| self.current_range_path());
        let (Some(path), Some(d)) = (path, self.range_data().cloned()) else {
            return self.flash("Open a file first", cx);
        };
        let Some(change) = d.changes.iter().find(|c| c.path == path) else { return };
        if change.is_generated() {
            return self.flash("Generated files do not need reviewing", cx);
        }
        let (Some(b), Some(c)) = (self.base.clone(), self.compare.clone()) else { return };
        let was = self.is_read(&path);
        self.undo.push(Undo { path: path.clone(), before: self.marks.clone() });
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        // Find the next file before the list changes under us.
        let next = self.next_unread_after(&path);
        self.marks.set(change, &b, &c, !was);
        self.write_marks();
        let name = path.rsplit('/').next().unwrap_or(&path).to_string();
        if was {
            self.flash_undo(format!("{name} is back to read"), cx);
        } else {
            let (done, all) = self.progress();
            let left = all - done;
            let msg =
                if left == 0 { format!("All {all} files reviewed") } else { format!("{name} reviewed, {left} to go") };
            if let Some(n) = next.filter(|_| go_on) {
                self.open_path(&n, cx);
            }
            self.flash_undo(msg, cx);
        }
        cx.notify();
    }

    fn toggle_commit_read(&mut self, cx: &mut Context<Self>) {
        let Some(c) = self.view_commit.as_ref().map(|v| v.info.clone()).or_else(|| self.selected_commit().cloned())
        else {
            return;
        };
        let sha = c.oid.to_string();
        self.undo.push(Undo { path: String::new(), before: self.marks.clone() });
        let was = self.marks.commits.contains(&sha);
        if was {
            self.marks.commits.retain(|s| *s != sha);
        } else {
            self.marks.commits.push(sha);
        }
        self.write_marks();
        self.flash_undo(format!("Commit {} {}", c.short(), if was { "is back to read" } else { "read" }), cx);
    }

    pub fn commit_read(&self, oid: Oid) -> bool {
        let sha = oid.to_string();
        self.marks.commits.contains(&sha)
    }

    pub fn undo_read(&mut self, cx: &mut Context<Self>) {
        let Some(u) = self.undo.pop() else { return self.flash("Nothing to undo", cx) };
        self.marks = u.before;
        self.write_marks();
        if !u.path.is_empty() && self.view_commit.is_none() {
            self.open_path(&u.path, cx);
        }
        self.flash("Mark undone", cx);
    }

    fn next_unread_after(&self, path: &str) -> Option<String> {
        let order = self.file_order();
        let at = order.iter().position(|p| p == path).map(|i| i + 1).unwrap_or(0);
        order[at..].iter().chain(order[..at].iter()).find(|p| *p != path && !self.is_read(p)).cloned()
    }

    /// `X`: next file that is not read.
    pub fn next_unread(&mut self, cx: &mut Context<Self>) {
        let here = self.current_range_path().unwrap_or_default();
        match self.next_unread_after(&here) {
            Some(p) => {
                if self.view_commit.is_some() {
                    self.leave_commit(cx);
                }
                self.open_path(&p, cx)
            }
            None if self.is_read(&here) || here.is_empty() => self.flash("Nothing left to read", cx),
            None => self.flash("This is the last file to read", cx),
        }
    }

    /// Contents of the shown file at the moment it was read, when it changed since.
    pub fn read_before(&self, path: &str) -> Option<Oid> {
        match self.read.get(path) {
            Some(Read::Stale(Some(o))) => Some(*o),
            _ => None,
        }
    }

    /// `v`: only what is new since the file was read, or the whole change again.
    pub fn toggle_since(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.current_range_path() else { return };
        if self.read_before(&path).is_none() {
            let why = if self.is_read(&path) {
                "Nothing changed since you read it"
            } else {
                "Mark a file as reviewed first; when it changes, v shows only what is new"
            };
            return self.flash(why, cx);
        }
        if !self.since.remove(&path) {
            self.since.insert(path);
        }
        self.reload_diff(cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::ChangeStatus;

    fn ch(path: &str, old: &str, new: &str) -> Change {
        let o = |h: &str| (!h.is_empty()).then(|| Oid::from_str(&format!("{h:0<40}")).unwrap());
        Change {
            status: ChangeStatus::Modified,
            path: path.into(),
            old_path: None,
            old_oid: o(old),
            new_oid: o(new),
            old_mode: 0,
            new_mode: 0,
            similarity: None,
            binary: false,
            additions: None,
            deletions: None,
        }
    }

    #[test]
    fn a_mark_follows_the_contents_not_the_name() {
        let mut m = Marks::default();
        let a = ch("a.rs", "1", "2");
        m.set(&a, "main", "feat", true);
        let state = |m: &Marks, c: &Change, b: &str| m.index(std::slice::from_ref(c), b, "feat").remove("a.rs");
        assert_eq!(state(&m, &a, "main"), Some(Read::Done));
        assert_eq!(state(&m, &a, "v1.0"), Some(Read::Done), "same contents under another base name");
        let newer = ch("a.rs", "1", "3");
        assert_eq!(state(&m, &newer, "main"), Some(Read::Stale(a.new_oid)), "changed since it was read");
        assert_eq!(state(&m, &newer, "v1.0"), None, "another comparison is simply not read");
        // Reading it again clears "changed since".
        m.set(&newer, "main", "feat", true);
        assert_eq!(state(&m, &newer, "main"), Some(Read::Done));
        m.set(&newer, "main", "feat", false);
        assert_eq!(state(&m, &newer, "main"), None);
    }

    #[test]
    fn deleted_files_can_be_read_too() {
        let mut m = Marks::default();
        let gone = ch("a.rs", "1", "");
        m.set(&gone, "main", "feat", true);
        assert_eq!(m.index(&[gone], "main", "feat").len(), 1);
    }
}
