//! Read-only git facade. Everything the UI needs from a repository goes through `Repo`.
//! Nothing here writes refs, the index or the working tree.

mod disk;
pub mod model;
pub mod work;

pub use model::*;

use anyhow::{anyhow, bail, Context as _, Result};
use git2::{BranchType, Delta, DiffFindOptions, ObjectType, Oid, Patch, Repository, Sort};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;

/// Max commits listed per direction; protects the UI from pathological histories.
pub const MAX_COMMITS: usize = 20_000;
/// Per-file blob size above which +/- stats are skipped in the change list.
pub const STATS_MAX_BYTES: u64 = 4 * 1024 * 1024;

/// Is it binary, and (added, removed) lines.
type LineStats = (bool, Option<(u32, u32)>);

/// From this many files on, line counts are worked out on several threads.
const PARALLEL_FILES: usize = 200;

pub struct Repo {
    repo: Repository,
    root: PathBuf,
    /// New objects of this handle go to memory (see `work.rs`).
    memory: Cell<bool>,
    file_rules: Cell<Option<disk::Rules>>,
    open_folders: RefCell<Vec<String>>,
}

impl From<Repository> for Repo {
    fn from(repo: Repository) -> Self {
        let root = repo.workdir().unwrap_or_else(|| repo.path()).to_path_buf();
        let root = root.canonicalize().unwrap_or(root);
        Self { repo, root, memory: Cell::new(false), file_rules: Cell::new(None), open_folders: Default::default() }
    }
}

/// Counts of files seen before: reading a comparison again only counts what is new.
static COUNTED: Mutex<Option<Counted>> = Mutex::new(None);

type Counted = HashMap<(Oid, Oid, Vec<u8>), LineStats>;

impl Repo {
    /// Opens the repository containing `path` (walks up to find the root).
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        let repo = Repository::discover(path).map_err(|_| anyhow!("Not a Git repository: {}", path.display()))?;
        Ok(repo.into())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn name(&self) -> String {
        self.root
            .file_name()
            .map(|n| n.to_string_lossy().trim_end_matches(".git").to_string())
            .unwrap_or_else(|| self.root.display().to_string())
    }

    /// No commits yet. Not `git2::Repository::is_empty`: libgit2 only treats a repo as empty
    /// when HEAD points at the *configured default* branch name, so `git init -b main` on a
    /// machine whose default is `master` read as "not empty". An unborn HEAD is the real test.
    pub fn is_empty(&self) -> bool {
        match self.repo.head() {
            Ok(_) => false,
            Err(e) => matches!(e.code(), git2::ErrorCode::UnbornBranch | git2::ErrorCode::NotFound),
        }
    }

    /// Short name of the checked-out branch, or `None` when detached/unborn.
    pub fn head_branch(&self) -> Option<String> {
        let head = self.repo.head().ok()?;
        if head.is_branch() {
            head.shorthand().ok().map(str::to_string)
        } else {
            None
        }
    }

    /// Local branches, remote-tracking branches and tags; newest first within each kind.
    pub fn refs(&self) -> Result<Vec<RefInfo>> {
        let head = self.head_branch();
        let mut out = Vec::new();
        for (bt, kind) in [(BranchType::Local, RefKind::Local), (BranchType::Remote, RefKind::Remote)] {
            for branch in self.repo.branches(Some(bt))? {
                let (branch, _) = branch?;
                let Some(name) = branch.name()?.map(str::to_string) else { continue };
                if kind == RefKind::Remote && name.ends_with("/HEAD") {
                    continue;
                }
                let Ok(commit) = branch.get().peel_to_commit() else { continue };
                out.push(RefInfo {
                    is_head: kind == RefKind::Local && head.as_deref() == Some(name.as_str()),
                    name,
                    kind,
                    target: commit.id(),
                    summary: summary_of(&commit),
                    time: commit.time().seconds(),
                });
            }
        }
        self.repo.tag_foreach(|oid, full| {
            let full = String::from_utf8_lossy(full);
            let name = full.trim_start_matches("refs/tags/").to_string();
            if let Ok(commit) = self.repo.find_object(oid, None).and_then(|o| o.peel_to_commit()) {
                out.push(RefInfo {
                    name,
                    kind: RefKind::Tag,
                    target: commit.id(),
                    summary: summary_of(&commit),
                    time: commit.time().seconds(),
                    is_head: false,
                });
            }
            true
        })?;
        out.sort_by(|a, b| {
            kind_rank(a.kind).cmp(&kind_rank(b.kind)).then(b.time.cmp(&a.time)).then(a.name.cmp(&b.name))
        });
        Ok(out)
    }

    /// Picks sensible defaults: base = main/master/develop/trunk (not HEAD when possible),
    /// compare = current branch (or the newest other local branch).
    pub fn default_range(&self, refs: &[RefInfo]) -> Option<(String, String)> {
        let locals: Vec<&RefInfo> = refs.iter().filter(|r| r.kind == RefKind::Local).collect();
        if locals.is_empty() {
            return None;
        }
        let head = self.head_branch();
        let preferred = ["main", "master", "develop", "trunk"];
        let base = preferred
            .iter()
            .find(|p| locals.iter().any(|r| r.name == **p) && head.as_deref() != Some(**p))
            .map(|s| s.to_string())
            .or_else(|| preferred.iter().find(|p| locals.iter().any(|r| r.name == **p)).map(|s| s.to_string()))
            .unwrap_or_else(|| locals[0].name.clone());
        let compare = head
            .filter(|h| *h != base)
            .or_else(|| locals.iter().find(|r| r.name != base).map(|r| r.name.clone()))
            .unwrap_or_else(|| base.clone());
        Some((base, compare))
    }

    /// Resolves a branch, tag, remote branch or SHA to a commit id.
    pub fn resolve(&self, name: &str) -> Result<Oid> {
        let obj = self.repo.revparse_single(name).with_context(|| format!("Unknown ref: {name}"))?;
        Ok(obj.peel_to_commit().with_context(|| format!("Not a commit: {name}"))?.id())
    }

    pub fn compare(&self, spec: &RangeSpec) -> Result<Comparison> {
        if work::is_work(&spec.compare) {
            return match work::work_folder(&spec.compare) {
                Some(other) => Repo::open(other)?.compare_work(spec),
                None => self.compare_work(spec),
            };
        }
        let base = self.resolve(&spec.base)?;
        let compare = self.resolve(&spec.compare)?;
        let merge_base = self.repo.merge_base(base, compare).ok();
        let mode = if merge_base.is_none() { RangeMode::Compare } else { spec.mode };
        let from_commit = match mode {
            RangeMode::PrMerge => merge_base.unwrap_or(base),
            RangeMode::Compare => base,
        };
        let source = DiffSource {
            old: Some(self.repo.find_commit(from_commit)?.tree_id()),
            new: self.repo.find_commit(compare)?.tree_id(),
        };
        Ok(Comparison {
            base,
            compare,
            merge_base,
            mode,
            ahead: self.commits_between(compare, base)?,
            behind: self.commits_between(base, compare)?,
            source,
            work: None,
        })
    }

    /// Commits reachable from `include` but not from `exclude`, newest first.
    fn commits_between(&self, include: Oid, exclude: Oid) -> Result<Vec<CommitInfo>> {
        if include == exclude {
            return Ok(Vec::new());
        }
        let mut walk = self.repo.revwalk()?;
        walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)?;
        walk.push(include)?;
        walk.hide(exclude)?;
        let mut out = Vec::new();
        for oid in walk.take(MAX_COMMITS) {
            out.push(self.commit_info(oid?)?);
        }
        Ok(out)
    }

    /// Newest commits reachable from any local branch (or HEAD), newest first.
    pub fn recent_commits(&self, limit: usize) -> Result<Vec<CommitInfo>> {
        if self.is_empty() {
            return Ok(Vec::new());
        }
        let mut walk = self.repo.revwalk()?;
        walk.set_sorting(Sort::TIME)?;
        walk.push_glob("refs/heads/*")?;
        if let Ok(head) = self.repo.head().and_then(|h| h.peel_to_commit()) {
            walk.push(head.id())?;
        }
        walk.take(limit).map(|oid| self.commit_info(oid?)).collect()
    }

    pub fn commit_info(&self, oid: Oid) -> Result<CommitInfo> {
        let c = self.repo.find_commit(oid)?;
        let author = c.author();
        Ok(CommitInfo {
            oid,
            summary: summary_of(&c),
            message: String::from_utf8_lossy(c.message_bytes()).trim_end().to_string(),
            author: author.name().unwrap_or("").to_string(),
            time: c.time().seconds(),
            parent_count: c.parent_count(),
        })
    }

    /// A commit's own changes: first parent → commit (empty tree for root commits).
    pub fn commit_source(&self, oid: Oid) -> Result<DiffSource> {
        let c = self.repo.find_commit(oid)?;
        let old = if c.parent_count() > 0 { Some(c.parent(0)?.tree_id()) } else { None };
        Ok(DiffSource { old, new: c.tree_id() })
    }

    fn tree_diff(&self, src: DiffSource) -> Result<git2::Diff<'_>> {
        src.old.into_iter().chain([src.new]).for_each(|id| self.bring(id));
        let old_tree = src.old.map(|o| self.repo.find_tree(o)).transpose()?;
        let new_tree = self.repo.find_tree(src.new)?;
        let mut opts = git2::DiffOptions::new();
        opts.context_lines(0).include_typechange(true);
        let mut diff = self.repo.diff_tree_to_tree(old_tree.as_ref(), Some(&new_tree), Some(&mut opts))?;
        // To find renames, the contents of files that came and went are compared.
        let gone = diff.deltas().any(|d| d.status() == Delta::Deleted);
        if gone && diff.deltas().any(|d| d.status() == Delta::Added) {
            for d in diff.deltas().filter(|d| matches!(d.status(), Delta::Added | Delta::Deleted)) {
                [d.old_file().id(), d.new_file().id()].into_iter().for_each(|id| self.bring(id));
            }
        }
        let mut find = DiffFindOptions::new();
        find.renames(true).copies(false).rename_limit(2000);
        diff.find_similar(Some(&mut find))?;
        Ok(diff)
    }

    /// Is it binary, and lines added / removed, for every file of `diff`. This is nearly all the
    /// time a large comparison takes (libgit2 looks up attributes per file), so large ones are
    /// shared out over a few threads, each with its own handle.
    fn all_line_stats(&self, src: DiffSource, diff: &git2::Diff) -> Vec<LineStats> {
        let n = diff.deltas().len();
        let threads = std::thread::available_parallelism().map(|t| t.get() / 2).unwrap_or(1).clamp(1, 8);
        let part = |repo: &Repo, diff: &git2::Diff, range: std::ops::Range<usize>| -> Vec<LineStats> {
            range.map(|i| repo.line_stats(diff, i)).collect()
        };
        if n < PARALLEL_FILES || threads == 1 {
            return part(self, diff, 0..n);
        }
        let (path, size) = (self.repo.path().to_path_buf(), n.div_ceil(threads));
        std::thread::scope(|s| {
            let jobs: Vec<_> = (0..n)
                .step_by(size)
                .map(|from| {
                    let (path, range) = (path.clone(), from..(from + size).min(n));
                    let job = s.spawn({
                        let range = range.clone();
                        move || {
                            let repo = Repo::from(Repository::open(path).ok()?);
                            let diff = repo.tree_diff(src).ok()?;
                            (diff.deltas().len() == n).then(|| part(&repo, &diff, range))
                        }
                    });
                    (range, job)
                })
                .collect();
            // A thread that could not open the repository: do its part here.
            jobs.into_iter()
                .flat_map(|(range, job)| job.join().ok().flatten().unwrap_or_else(|| part(self, diff, range)))
                .collect()
        })
    }

    fn line_stats(&self, diff: &git2::Diff, idx: usize) -> LineStats {
        let Some(delta) = diff.get_delta(idx) else { return (false, None) };
        let path = delta.new_file().path_bytes().map(<[u8]>::to_vec).unwrap_or_default();
        let key = (delta.old_file().id(), delta.new_file().id(), path);
        if let Some(s) = COUNTED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_default().get(&key) {
            return *s;
        }
        let stats = self.count_lines(diff, idx, &delta);
        let mut all = COUNTED.lock().unwrap_or_else(|e| e.into_inner());
        let all = all.get_or_insert_default();
        if all.len() > 200_000 {
            all.clear();
        }
        all.insert(key, stats);
        stats
    }

    fn count_lines(&self, diff: &git2::Diff, idx: usize, delta: &git2::DiffDelta) -> LineStats {
        let big = |id: Oid| nonzero(id).is_some_and(|o| self.blob_size(o) > STATS_MAX_BYTES);
        if big(delta.old_file().id()) || big(delta.new_file().id()) {
            return (false, None);
        }
        let (old, new) = (delta.old_file().id(), delta.new_file().id());
        // Without `.gitattributes` there is nothing to look up per file, which is what takes long.
        let quick = !self.has_rules() && !self.is_module(delta);
        let texts = quick.then(|| Some((self.bytes_of(old)?, self.bytes_of(new)?))).flatten();
        let mut opts = git2::DiffOptions::new();
        opts.context_lines(0);
        let patch = match &texts {
            Some((a, b)) => Patch::from_buffers(a, None, b, None, Some(&mut opts)).ok(),
            None => {
                [old, new].into_iter().for_each(|id| self.bring(id));
                Patch::from_diff(diff, idx).ok().flatten()
            }
        };
        let Some(patch) = patch else { return (false, None) };
        let binary = patch.delta().flags().is_binary();
        let lines = patch.line_stats().ok().filter(|_| !binary).map(|(_, a, d)| (a as u32, d as u32));
        (binary, lines)
    }

    /// Changed files between two trees, with rename detection and per-file stats.
    pub fn changes(&self, src: DiffSource) -> Result<Vec<Change>> {
        let diff = self.tree_diff(src)?;
        let stats = self.all_line_stats(src, &diff);

        let mut out = Vec::with_capacity(diff.deltas().len());
        for (idx, delta) in diff.deltas().enumerate() {
            let status = match delta.status() {
                Delta::Added => ChangeStatus::Added,
                Delta::Deleted => ChangeStatus::Deleted,
                Delta::Modified => ChangeStatus::Modified,
                Delta::Renamed => ChangeStatus::Renamed,
                Delta::Copied => ChangeStatus::Copied,
                Delta::Typechange => ChangeStatus::TypeChange,
                _ => continue,
            };
            let old_path = delta.old_file().path().map(|p| p.to_string_lossy().to_string());
            let new_path = delta.new_file().path().map(|p| p.to_string_lossy().to_string());
            let path = match status {
                ChangeStatus::Deleted => old_path.clone(),
                _ => new_path.clone(),
            }
            .unwrap_or_default();
            let old_oid = nonzero(delta.old_file().id());
            let new_oid = nonzero(delta.new_file().id());
            let old_mode = u32::from(delta.old_file().mode());
            let new_mode = u32::from(delta.new_file().mode());
            let is_sub = old_mode == 0o160000 || new_mode == 0o160000;

            let old_size = old_oid.filter(|_| !is_sub).map(|o| self.blob_size(o)).unwrap_or(0);
            let new_size = new_oid.filter(|_| !is_sub).map(|o| self.blob_size(o)).unwrap_or(0);
            let (mut binary, mut additions, mut deletions) = (delta.flags().is_binary(), None, None);
            if !is_sub && old_size.max(new_size) <= STATS_MAX_BYTES {
                let (bin, lines) = stats[idx];
                binary |= bin;
                if let Some((a, d)) = lines.filter(|_| !binary) {
                    (additions, deletions) = (Some(a), Some(d));
                }
            }

            out.push(Change {
                status,
                old_path: matches!(status, ChangeStatus::Renamed | ChangeStatus::Copied).then_some(old_path).flatten(),
                path,
                old_oid,
                new_oid,
                old_mode,
                new_mode,
                similarity: matches!(status, ChangeStatus::Renamed | ChangeStatus::Copied)
                    .then(|| similarity_of(&delta)),
                binary,
                additions,
                deletions,
            });
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    fn is_module(&self, delta: &git2::DiffDelta) -> bool {
        [delta.old_file().mode(), delta.new_file().mode()].contains(&git2::FileMode::Commit)
    }

    /// Contents of a blob; nothing for a side that does not exist.
    fn bytes_of(&self, id: Oid) -> Option<Arc<[u8]>> {
        if id.is_zero() {
            return Some(Arc::from([]));
        }
        work::in_mind(id).or_else(|| self.repo.find_blob(id).ok().map(|b| Arc::from(b.content())))
    }

    fn blob_size(&self, oid: Oid) -> u64 {
        if let Some(data) = work::in_mind(oid) {
            return data.len() as u64;
        }
        self.repo.odb().and_then(|odb| odb.read_header(oid)).map(|(size, _)| size as u64).unwrap_or(0)
    }

    /// Full line-level diff of one change.
    pub fn file_diff(&self, change: &Change, opts: DiffOptions) -> Result<FileDiff> {
        let old_size = change.old_oid.filter(|_| !change.is_submodule()).map(|o| self.blob_size(o)).unwrap_or(0);
        let new_size = change.new_oid.filter(|_| !change.is_submodule()).map(|o| self.blob_size(o)).unwrap_or(0);
        let mut fd = FileDiff {
            path: change.path.clone(),
            body: DiffBody::Text,
            old_size,
            new_size,
            total_lines: 0,
            text: Arc::from(""),
            lines: Vec::new(),
            hunks: Vec::new(),
            non_utf8: false,
            old_no_newline: false,
            new_no_newline: false,
            unchanged: None,
        };
        if change.is_submodule() {
            fd.body = DiffBody::Submodule { old: change.old_oid, new: change.new_oid };
            return Ok(fd);
        }
        if !opts.force && old_size.max(new_size) > opts.max_bytes {
            fd.body = DiffBody::TooLarge;
            return Ok(fd);
        }

        change.old_oid.into_iter().chain(change.new_oid).for_each(|id| self.bring(id));
        let old_blob = change.old_oid.map(|o| self.repo.find_blob(o)).transpose()?;
        let new_blob = change.new_oid.map(|o| self.repo.find_blob(o)).transpose()?;
        let old_bytes: &[u8] = old_blob.as_ref().map(|b| b.content()).unwrap_or(&[]);
        let new_bytes: &[u8] = new_blob.as_ref().map(|b| b.content()).unwrap_or(&[]);
        if change.binary
            || old_blob.as_ref().is_some_and(|b| b.is_binary())
            || new_blob.as_ref().is_some_and(|b| b.is_binary())
        {
            fd.body = DiffBody::Binary;
            return Ok(fd);
        }
        let old_path = change.old_path.as_deref().unwrap_or(&change.path);
        fill_text_diff(&mut fd, old_bytes, new_bytes, old_path, &change.path, opts)?;
        Ok(fd)
    }

    /// Changes plus diff source for a single commit.
    pub fn commit_changes(&self, oid: Oid) -> Result<(DiffSource, Vec<Change>)> {
        let src = self.commit_source(oid)?;
        Ok((src, self.changes(src)?))
    }

    pub fn object_kind(&self, oid: Oid) -> Option<ObjectType> {
        self.repo.find_object(oid, None).ok().and_then(|o| o.kind())
    }
}

/// Line diff of two arbitrary buffers — no repository needed (scratch / file-to-file diffs).
/// Same engine, gating and output shape as `Repo::file_diff`.
pub fn diff_buffers(old: &[u8], new: &[u8], old_label: &str, new_label: &str, opts: DiffOptions) -> Result<FileDiff> {
    let mut fd = FileDiff {
        path: new_label.to_string(),
        body: DiffBody::Text,
        old_size: old.len() as u64,
        new_size: new.len() as u64,
        total_lines: 0,
        text: Arc::from(""),
        lines: Vec::new(),
        hunks: Vec::new(),
        non_utf8: false,
        old_no_newline: false,
        new_no_newline: false,
        unchanged: None,
    };
    if !opts.force && fd.old_size.max(fd.new_size) > opts.max_bytes {
        fd.body = DiffBody::TooLarge;
        return Ok(fd);
    }
    if looks_binary(old) || looks_binary(new) {
        fd.body = DiffBody::Binary;
        return Ok(fd);
    }
    fill_text_diff(&mut fd, old, new, old_label, new_label, opts)?;
    Ok(fd)
}

/// Git's heuristic: a NUL byte in the first 8000 bytes means binary.
pub fn looks_binary(b: &[u8]) -> bool {
    b[..b.len().min(8000)].contains(&0)
}

fn fill_text_diff(
    fd: &mut FileDiff,
    old_bytes: &[u8],
    new_bytes: &[u8],
    old_path: &str,
    new_path: &str,
    opts: DiffOptions,
) -> Result<()> {
    fd.non_utf8 = std::str::from_utf8(old_bytes).is_err() || std::str::from_utf8(new_bytes).is_err();
    fd.total_lines = bytecount_lines(if new_bytes.is_empty() { old_bytes } else { new_bytes });

    let mut gopts = git2::DiffOptions::new();
    gopts.context_lines(opts.context_lines).ignore_whitespace(opts.ignore_whitespace).force_text(true);
    let patch = Patch::from_buffers(
        old_bytes,
        Some(Path::new(old_path)),
        new_bytes,
        Some(Path::new(new_path)),
        Some(&mut gopts),
    )?;

    let mut text = String::with_capacity(old_bytes.len().max(new_bytes.len()));
    for h in 0..patch.num_hunks() {
        let (hunk, n) = patch.hunk(h)?;
        let first_line = fd.lines.len();
        for l in 0..n {
            let line = patch.line_in_hunk(h, l)?;
            let kind = match line.origin() {
                ' ' => LineKind::Context,
                '+' => LineKind::Added,
                '-' => LineKind::Removed,
                // "\ No newline at end of file" markers (libgit2 EOFNL origins):
                // '>' old lacks a final LF, '<' new lacks it, '=' both lack it.
                '>' => {
                    fd.old_no_newline = true;
                    continue;
                }
                '<' => {
                    fd.new_no_newline = true;
                    continue;
                }
                '=' => {
                    fd.old_no_newline = true;
                    fd.new_no_newline = true;
                    continue;
                }
                _ => continue,
            };
            let content = String::from_utf8_lossy(line.content());
            let content = content.trim_end_matches('\n').trim_end_matches('\r');
            let start = text.len();
            text.push_str(content);
            fd.lines.push(DiffLine {
                kind,
                old_no: line.old_lineno(),
                new_no: line.new_lineno(),
                range: start..text.len(),
            });
        }
        let header = String::from_utf8_lossy(hunk.header()).to_string();
        fd.hunks.push(Hunk {
            old_start: hunk.old_start(),
            old_lines: hunk.old_lines(),
            new_start: hunk.new_start(),
            new_lines: hunk.new_lines(),
            context: hunk_context(&header),
            first_line,
            line_count: fd.lines.len() - first_line,
        });
    }
    if fd.lines.is_empty() && !(old_bytes.is_empty() && new_bytes.is_empty()) {
        // Nothing changed (or only ignored whitespace): show the whole file as context.
        fd.unchanged = Some(if old_bytes == new_bytes { Unchanged::Identical } else { Unchanged::WhitespaceOnly });
        let src = String::from_utf8_lossy(new_bytes);
        for (i, l) in src.lines().enumerate() {
            let start = text.len();
            text.push_str(l.trim_end_matches('\r'));
            let n = i as u32 + 1;
            fd.lines.push(DiffLine {
                kind: LineKind::Context,
                old_no: Some(n),
                new_no: Some(n),
                range: start..text.len(),
            });
        }
        let n = fd.lines.len() as u32;
        fd.hunks.push(Hunk {
            old_start: 1,
            old_lines: n,
            new_start: 1,
            new_lines: n,
            context: String::new(),
            first_line: 0,
            line_count: n as usize,
        });
    }
    fd.text = Arc::from(text);
    Ok(())
}

fn summary_of(c: &git2::Commit<'_>) -> String {
    c.summary_bytes().map(|b| String::from_utf8_lossy(b).into_owned()).unwrap_or_default()
}

fn kind_rank(k: RefKind) -> u8 {
    match k {
        RefKind::Local => 0,
        RefKind::Remote => 1,
        RefKind::Tag => 2,
    }
}

fn nonzero(oid: Oid) -> Option<Oid> {
    (!oid.is_zero()).then_some(oid)
}

fn similarity_of(delta: &git2::DiffDelta<'_>) -> u16 {
    // libgit2 exposes similarity only via the raw struct.
    use git2::Binding;
    unsafe { (*delta.raw()).similarity }
}

fn hunk_context(header: &str) -> String {
    // "@@ -1,3 +1,4 @@ fn main() {\n" → "fn main() {"
    header.trim_end().splitn(3, "@@").nth(2).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn bytecount_lines(b: &[u8]) -> usize {
    if b.is_empty() {
        return 0;
    }
    let n = b.iter().filter(|&&c| c == b'\n').count();
    if b.last() == Some(&b'\n') {
        n
    } else {
        n + 1
    }
}

/// Validates both refs exist before a comparison is attempted; returns a user-facing error.
pub fn validate_spec(repo: &Repo, spec: &RangeSpec) -> Result<()> {
    if spec.base.is_empty() || spec.compare.is_empty() {
        bail!("Pick both a base and a compare branch");
    }
    repo.resolve(&spec.base)?;
    repo.resolve(&spec.compare)?;
    Ok(())
}

#[cfg(test)]
mod tests;
