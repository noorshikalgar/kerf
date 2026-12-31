//! What is not committed yet, as one more thing to compare.
//!
//! The state of a folder is turned into git objects that live only in memory: the changed files
//! become blobs, and a tree is built over them. From there on it is compared, searched and marked
//! as read like any commit, and a file keeps its mark when it gets committed as it is. No file is
//! created or changed in the repository, and the index is only read.

use super::disk::Found;
use super::*;
use git2::{Index, IndexEntry, IndexTime, Tree};
use std::collections::hash_map::DefaultHasher;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::sync::Mutex;

/// The folder of the open repository, where a branch name could stand. `:` is not allowed in
/// branch names. Another worktree adds its path: `:work:C:/shop-summer`.
pub const WORK: &str = ":work";
/// The last commit of the folder that is compared.
pub const HEAD: &str = "HEAD";
/// A new folder with more files than this stays one closed line until it is opened.
pub const MANY: usize = 200;
/// Everything read for one look at a folder.
const BIG_ALL: u64 = 512 * 1024 * 1024;

pub fn is_work(name: &str) -> bool {
    name == WORK || work_folder(name).is_some()
}

/// Path of another worktree in a name.
pub fn work_folder(name: &str) -> Option<&Path> {
    name.strip_prefix(WORK)?.strip_prefix(':').map(Path::new)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Part {
    #[default]
    All,
    Staged,
    Unstaged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Why {
    /// A new folder with very many files.
    Many,
    Big,
    Unreadable,
    /// A repository of its own inside this one.
    Repository,
}

/// Something that changed but is not read. It is always named, never silently left out.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Aside {
    pub path: String,
    pub files: usize,
    pub why: Why,
}

/// What is known about the folder beside its changed files.
#[derive(Debug, Clone, Default)]
pub struct Work {
    pub asides: Vec<Aside>,
    /// Files with something staged.
    pub staged: HashSet<String>,
    /// Changes when a file, the index or the last commit does.
    pub stamp: u64,
}

/// A folder this repository is checked out in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// As it stands in a comparison: `WORK`, or with its path.
    pub name: String,
    pub title: String,
    pub branch: Option<String>,
    pub files: usize,
    /// Folders that are named, not read: very large new ones, and repositories of their own.
    pub closed: usize,
}

impl Folder {
    pub fn clean(&self) -> bool {
        self.files + self.closed == 0
    }
}

struct Changed {
    path: String,
    staged: bool,
    /// What is on disk, where that is not what the index has.
    found: Option<Found>,
}

struct Scan {
    files: Vec<Changed>,
    asides: Vec<Aside>,
    stamp: u64,
}

// ───────────────────────────── objects in memory ─────────────────────────────

/// Every task opens the repository for itself, so what one made in memory is kept here for all.
#[derive(Default)]
struct Kept {
    objects: HashMap<Oid, (ObjectType, Arc<[u8]>)>,
    /// Oldest first.
    order: VecDeque<Oid>,
    bytes: usize,
    /// Newest last: (what it was made from, its trees, all objects it needs).
    looks: VecDeque<(u64, Look, Vec<Oid>)>,
}

#[derive(Clone)]
struct Look {
    index: Oid,
    all: Oid,
    asides: Vec<Aside>,
}

/// Looks at a folder that stay whole, and what may stay besides them (so "only what is new since
/// I read it" still knows the older text).
const LOOKS: usize = 8;
const SPARE: usize = 128 * 1024 * 1024;

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);

fn kept<T>(f: impl FnOnce(&mut Kept) -> T) -> T {
    let mut k = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    f(k.get_or_insert_with(Kept::default))
}

/// Contents that are only in memory.
pub(super) fn in_mind(id: Oid) -> Option<Arc<[u8]>> {
    kept(|k| k.objects.get(&id).map(|o| o.1.clone()))
}

/// Folders listed in a stored tree: `mode name\0` and 20 bytes of id, again and again.
fn trees_in(data: &[u8]) -> Vec<Oid> {
    let (mut out, mut rest) = (Vec::new(), data);
    while let Some(end) = rest.iter().position(|b| *b == 0) {
        let Some(id) = rest.get(end + 1..end + 21) else { break };
        if rest.starts_with(b"40000 ") {
            out.extend(Oid::from_bytes(id));
        }
        rest = &rest[end + 21..];
    }
    out
}

impl Kept {
    fn put(&mut self, id: Oid, kind: ObjectType, data: &[u8]) {
        if self.objects.contains_key(&id) {
            return;
        }
        self.bytes += data.len();
        self.objects.insert(id, (kind, data.into()));
        self.order.push_back(id);
    }

    fn tidy(&mut self) {
        while self.looks.len() > LOOKS {
            self.looks.pop_front();
        }
        if self.bytes <= SPARE {
            return;
        }
        let needed: HashSet<Oid> = self.looks.iter().flat_map(|l| l.2.iter().copied()).collect();
        let mut stay = VecDeque::new();
        for id in std::mem::take(&mut self.order) {
            if self.bytes > SPARE && !needed.contains(&id) {
                if let Some((_, data)) = self.objects.remove(&id) {
                    self.bytes -= data.len();
                }
            } else {
                stay.push_back(id);
            }
        }
        self.order = stay;
    }
}

impl Repo {
    /// Objects that exist only in memory become readable through this handle.
    pub(super) fn bring(&self, id: Oid) {
        let list = kept(|k| {
            if !k.objects.contains_key(&id) {
                return Vec::new();
            }
            // A tree needs the trees below it. The files in it are asked for one by one.
            let (mut out, mut todo, mut seen) = (Vec::new(), vec![id], HashSet::new());
            while let Some(id) = todo.pop() {
                let Some(o) = k.objects.get(&id).filter(|_| seen.insert(id)) else { continue };
                if o.0 == ObjectType::Tree {
                    todo.extend(trees_in(&o.1));
                }
                out.push(o.clone());
            }
            out
        });
        if list.is_empty() || !self.in_memory() {
            return;
        }
        if let Ok(odb) = self.repo.odb() {
            if odb.exists_ext(id, git2::OdbLookupFlags::NO_REFRESH) {
                return;
            }
            for (kind, data) in list {
                let _ = odb.write(kind, &data);
            }
        }
    }

    /// From here on this handle writes new objects to memory. `false`: it could not be set up,
    /// so nothing may be written.
    pub(super) fn in_memory(&self) -> bool {
        if self.memory.get() {
            return true;
        }
        let ok = self.repo.odb().and_then(|odb| odb.add_new_mempack_backend(1000).map(|_| ())).is_ok();
        self.memory.set(ok);
        ok
    }

    pub fn has_text(&self, id: Oid) -> bool {
        self.bring(id);
        self.repo.find_blob(id).is_ok()
    }
}

// ───────────────────────────── looking at a folder ─────────────────────────────

impl Repo {
    pub(super) fn opened(&self, folder: &str) -> bool {
        self.open_folders.borrow().iter().any(|f| f == folder)
    }

    fn scan(&self, opened: &[String]) -> Result<Scan> {
        *self.open_folders.borrow_mut() = opened.to_vec();
        let index = self.repo.index()?;
        let head = self.repo.head().ok().and_then(|h| h.peel_to_tree().ok());
        let mut files: BTreeMap<String, Changed> = BTreeMap::new();
        for d in self.repo.diff_tree_to_index(head.as_ref(), Some(&index), None)?.deltas() {
            let Some(p) = d.new_file().path_bytes().or(d.old_file().path_bytes()) else { continue };
            let path = String::from_utf8_lossy(p).to_string();
            let staged = d.status() != Delta::Conflicted;
            files.insert(path.clone(), Changed { path, staged, found: None });
        }
        let disk = self.disk(&index)?;
        let mut asides = Vec::new();
        let mut found = disk.files;
        for (path, list, inner) in disk.folders {
            asides.extend(inner.into_iter().map(|path| Aside { path, files: 0, why: Why::Repository }));
            match list.first() {
                Some((_, Found::Closed(Why::Many))) => asides.push(Aside { path, files: list.len(), why: Why::Many }),
                _ => found.extend(list),
            }
        }
        asides.extend(disk.repositories.into_iter().map(|path| Aside { path, files: 0, why: Why::Repository }));
        asides.sort_by(|a, b| a.path.cmp(&b.path));
        for (path, f) in found {
            match f {
                Found::Closed(why) => asides.push(Aside { path, files: 1, why }),
                f => {
                    let c = Changed { path: path.clone(), staged: false, found: None };
                    files.entry(path).or_insert(c).found = Some(f);
                }
            }
        }
        // A conflict solved as it was before is no change.
        let files: Vec<Changed> = files.into_values().filter(|c| c.staged || c.found.is_some()).collect();

        let mut h = DefaultHasher::new();
        self.repo.head().ok().and_then(|r| r.target()).map(|o| o.to_string()).hash(&mut h);
        self.repo.workdir().hash(&mut h);
        for c in &files {
            let staged = c.staged.then(|| index.get_path(Path::new(&c.path), 0).map(|e| (e.id.to_string(), e.mode)));
            (&c.path, staged, &c.found).hash(&mut h);
        }
        asides.hash(&mut h);
        Ok(Scan { files, asides, stamp: h.finish() })
    }

    /// Paths of all changes, as `git status` lists them.
    #[cfg(test)]
    pub fn work_paths(&self, opened: &[String]) -> Result<Vec<String>> {
        let s = self.scan(opened)?;
        Ok(s.files.into_iter().map(|c| c.path).chain(s.asides.into_iter().map(|a| a.path)).collect())
    }

    /// Changed files in this folder, closed folders, and a number that changes with any of them.
    pub fn work_state(&self, opened: &[String]) -> Result<(usize, usize, u64)> {
        let s = self.scan(opened)?;
        Ok((s.files.len(), s.asides.len(), s.stamp))
    }

    fn look(&self, scan: &Scan, head: &Tree) -> Result<Look> {
        if let Some(l) = kept(|k| k.looks.iter().find(|l| l.0 == scan.stamp).map(|l| l.1.clone())) {
            self.bring(l.all);
            return Ok(l);
        }
        if !self.in_memory() {
            bail!("The changes could not be read into memory");
        }
        let root = self.repo.workdir().ok_or_else(|| anyhow!("This repository has no folder with files"))?;
        let real = self.repo.index()?;
        let mut asides = scan.asides.clone();
        let mut made = Vec::new();

        let mut ix = Index::new()?;
        ix.read_tree(head)?;
        for c in scan.files.iter().filter(|c| c.staged) {
            match real.get_path(Path::new(&c.path), 0) {
                Some(e) => ix.add(&e)?,
                None => ix.remove_path(Path::new(&c.path))?,
            }
        }
        let index = ix.write_tree_to(&self.repo)?;

        let mut left = BIG_ALL;
        let odb = self.repo.odb()?;
        for c in &scan.files {
            let path = Path::new(&c.path);
            match &c.found {
                None | Some(Found::Closed(_)) => {}
                // A file in a conflict may not be in the last commit.
                Some(Found::Gone) => drop(ix.remove_path(path)),
                Some(Found::Module(id)) => ix.add(&entry(&c.path, *id, 0o160000))?,
                Some(Found::File { id, mode }) => {
                    let old = kept(|k| k.objects.get(id).map(|o| o.1.clone()));
                    let data = match old {
                        Some(d) => Ok(d),
                        None => self.stored(&root.join(path), &c.path).map(Arc::from),
                    };
                    let data: Arc<[u8]> = match data {
                        Ok(d) if (d.len() as u64) <= left => d,
                        other => {
                            let why = other.err().unwrap_or(Why::Big);
                            asides.push(Aside { path: c.path.clone(), files: 1, why });
                            continue;
                        }
                    };
                    left -= data.len() as u64;
                    let id = odb.write(ObjectType::Blob, &data)?;
                    kept(|k| k.put(id, ObjectType::Blob, &data));
                    made.push(id);
                    ix.add(&entry(&c.path, id, *mode))?;
                }
            }
        }
        let all = ix.write_tree_to(&self.repo)?;

        let (index_tree, all_tree) = (self.repo.find_tree(index)?, self.repo.find_tree(all)?);
        self.new_trees(&index_tree, Some(head), &mut made)?;
        self.new_trees(&all_tree, Some(head), &mut made)?;
        let look = Look { index, all, asides };
        kept(|k| {
            for id in &made {
                if k.objects.contains_key(id) {
                    continue;
                }
                if let Ok(o) = odb.read(*id) {
                    k.put(*id, o.kind(), o.data());
                }
            }
            k.looks.push_back((scan.stamp, look.clone(), made));
            k.tidy();
        });
        Ok(look)
    }

    /// Trees below `new` that are not at the same place in `old`.
    fn new_trees(&self, new: &Tree, old: Option<&Tree>, out: &mut Vec<Oid>) -> Result<()> {
        if old.is_some_and(|o| o.id() == new.id()) {
            return Ok(());
        }
        out.push(new.id());
        for e in new.iter().filter(|e| e.kind() == Some(ObjectType::Tree)) {
            let was = old.and_then(|o| o.get_name_bytes(e.name_bytes())).filter(|w| w.kind() == e.kind());
            if was.as_ref().is_some_and(|w| w.id() == e.id()) {
                continue;
            }
            let was = was.and_then(|w| self.repo.find_tree(w.id()).ok());
            self.new_trees(&self.repo.find_tree(e.id())?, was.as_ref(), out)?;
        }
        Ok(())
    }

    /// `spec.compare` is this folder as it is now.
    pub(super) fn compare_work(&self, spec: &RangeSpec) -> Result<Comparison> {
        let head = self.resolve(HEAD).context("There is no commit to compare with yet")?;
        let from_head = spec.base == HEAD;
        let base = self.resolve(&spec.base)?;
        let merge_base = self.repo.merge_base(base, head).ok();
        let mode = if merge_base.is_none() { RangeMode::Compare } else { spec.mode };
        let head_tree = self.repo.find_commit(head)?.tree()?;
        let scan = self.scan(&spec.opened)?;
        let look = self.look(&scan, &head_tree)?;
        let source = match spec.part {
            Part::Staged if from_head => DiffSource { old: Some(head_tree.id()), new: look.index },
            Part::Unstaged if from_head => DiffSource { old: Some(look.index), new: look.all },
            _ => {
                let from = if mode == RangeMode::PrMerge { merge_base.unwrap_or(base) } else { base };
                DiffSource { old: Some(self.repo.find_commit(from)?.tree_id()), new: look.all }
            }
        };
        let work = Work {
            asides: if from_head && spec.part == Part::Staged { Vec::new() } else { look.asides },
            staged: scan.files.iter().filter(|c| c.staged).map(|c| c.path.clone()).collect(),
            stamp: scan.stamp,
        };
        // Beside the uncommitted files stand the commits of the branch one came from.
        let known =
            if from_head { spec.since.as_deref().and_then(|s| self.resolve(s).ok()).unwrap_or(head) } else { base };
        Ok(Comparison {
            base,
            compare: head,
            merge_base,
            mode,
            ahead: self.commits_between(head, known)?,
            behind: if from_head { Vec::new() } else { self.commits_between(base, head)? },
            source,
            work: Some(work),
        })
    }

    /// Every folder this repository is checked out in, the open one first, each with its state.
    pub fn folders(&self, opened: &[String]) -> Vec<(Folder, u64)> {
        let real = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
        let mut out = Vec::new();
        let mut seen = Vec::new();
        let mut add = |repo: &Repo, name: String| {
            let Some(dir) = repo.repo.workdir().map(real) else { return };
            if seen.contains(&dir) || repo.is_empty() {
                return;
            }
            let title = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let (files, closed, stamp) = repo.work_state(opened).unwrap_or_default();
            out.push((Folder { name, title, branch: repo.head_branch(), files, closed }, stamp));
            seen.push(dir);
        };
        add(self, WORK.into());
        let mut others: Vec<PathBuf> = Vec::new();
        if self.repo.is_worktree() {
            others.extend(self.repo.commondir().parent().map(Path::to_path_buf));
        }
        if let Ok(names) = self.repo.worktrees() {
            let found = names.iter().flatten().flatten().filter_map(|n| self.repo.find_worktree(n).ok());
            others.extend(found.filter(|w| w.validate().is_ok()).map(|w| w.path().to_path_buf()));
        }
        for dir in others {
            // The parent of a bare repository is not a folder of it.
            if let Ok(r) = Repository::open(&dir) {
                let path = dir.to_string_lossy().trim_end_matches(['/', '\\']).to_string();
                add(&Repo::from(r), format!("{WORK}:{path}"));
            }
        }
        out
    }

    /// Changes when a branch, a tag or the checked-out commit does.
    pub fn refs_state(&self) -> u64 {
        let mut h = DefaultHasher::new();
        if let Ok(list) = self.repo.references() {
            for r in list.flatten() {
                (r.name_bytes(), r.target().map(|o| o.to_string())).hash(&mut h);
            }
        }
        if let Ok(head) = self.repo.find_reference(HEAD) {
            (head.symbolic_target_bytes(), head.target().map(|o| o.to_string())).hash(&mut h);
        }
        h.finish()
    }
}

fn entry(path: &str, id: Oid, mode: u32) -> IndexEntry {
    let zero = IndexTime::new(0, 0);
    IndexEntry {
        ctime: zero,
        mtime: zero,
        dev: 0,
        ino: 0,
        mode,
        uid: 0,
        gid: 0,
        file_size: 0,
        id,
        flags: 0,
        flags_extended: 0,
        path: path.as_bytes().to_vec(),
    }
}
