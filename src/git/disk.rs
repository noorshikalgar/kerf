//! What differs between the index and the files on disk, without opening files that did not
//! change. libgit2 has this too, but looks up the rules for line endings for every changed file at
//! every look, which takes a minute for some thousand files. Here a file is read when its time or
//! size is not what the index says, once, and the answer is kept until it is saved again.

use super::work::Why;
use super::*;
use git2::{Index, IndexEntry, StatusOptions};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

/// Larger files are named, not read.
pub const BIG_FILE: u64 = 64 * 1024 * 1024;

const LINK: u32 = 0o120000;
const MODULE: u32 = 0o160000;
const RUNS: u32 = 0o100755;

/// What stands on disk where the index says something else.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Found {
    Gone,
    File {
        id: Oid,
        mode: u32,
    },
    /// Another commit of a submodule.
    Module(Oid),
    Closed(Why),
}

/// Folder, its files, repositories inside it.
type NewFolder<T> = (String, Vec<T>, Vec<String>);
/// A file to read, and what the index has for it.
type ToRead = (String, Stamp, Option<(Oid, u32)>);

pub struct Disk {
    /// Sorted by path.
    pub files: Vec<(String, Found)>,
    /// New folders with everything git does not ignore in them: files, and repositories inside.
    pub folders: Vec<NewFolder<(String, Found)>>,
    pub repositories: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Stamp {
    size: u64,
    /// Nanoseconds since 1970.
    time: i128,
    link: bool,
    runs: bool,
}

impl Stamp {
    fn of(m: &std::fs::Metadata) -> Self {
        let time = m.modified().unwrap_or(UNIX_EPOCH);
        #[cfg(unix)]
        let runs = std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0;
        #[cfg(not(unix))]
        let runs = false;
        Self { size: m.len(), time: nanos(time), link: m.is_symlink(), runs }
    }

    fn is(&self, e: &IndexEntry) -> bool {
        let (secs, part) = (e.mtime.seconds() as u32, e.mtime.nanoseconds());
        e.file_size == self.size as u32
            && secs == self.time.div_euclid(1_000_000_000) as u32
            && (part == 0 || part == self.time.rem_euclid(1_000_000_000) as u32)
    }
}

fn nanos(t: SystemTime) -> i128 {
    match t.duration_since(UNIX_EPOCH) {
        Ok(d) => d.as_nanos() as i128,
        Err(e) => -(e.duration().as_nanos() as i128),
    }
}

/// How files become what git stores.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Rules {
    /// There are `.gitattributes`: only libgit2 knows them all.
    attributes: bool,
    crlf: bool,
}

type Known = HashMap<PathBuf, (u64, i128, Rules, Oid)>;
/// Contents of files on disk that were read before.
static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
/// Per folder: state of all ignore files, and what they say about a path.
type Ignored = HashMap<PathBuf, (u64, HashMap<String, bool>)>;
static IGNORED: Mutex<Option<Ignored>> = Mutex::new(None);

fn locked<T: Default, R>(m: &Mutex<Option<T>>, f: impl FnOnce(&mut T) -> R) -> R {
    f(m.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(T::default))
}

/// Same rule as git's: text, unless there is a zero, a lone carriage return, or much that cannot
/// be printed.
fn is_text(data: &[u8]) -> bool {
    let (mut odd, mut plain) = (0usize, 0usize);
    for (i, b) in data.iter().enumerate() {
        match b {
            0 => return false,
            b'\r' if data.get(i + 1) != Some(&b'\n') => return false,
            b'\r' | b'\n' => {}
            8 | 9 | 12 | 27 => plain += 1,
            127 | 0..=31 => odd += 1,
            _ => plain += 1,
        }
    }
    // A DOS end-of-file mark does not count.
    if data.last() == Some(&26) {
        odd -= 1;
    }
    plain >> 7 >= odd
}

fn without_cr(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    for (i, b) in data.iter().enumerate() {
        if *b != b'\r' || data.get(i + 1) != Some(&b'\n') {
            out.push(*b);
        }
    }
    out
}

impl Repo {
    fn rules(&self, index: &Index) -> Rules {
        let config = self.repo.config().and_then(|mut c| c.snapshot()).ok();
        let text = |k: &str| config.as_ref().and_then(|c| c.get_string(k).ok());
        let own = text("core.attributesfile").is_some();
        let home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).or_else(|| {
            let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
            Some(PathBuf::from(home).join(".config"))
        });
        let attributes = own
            || home.is_some_and(|h| h.join("git/attributes").exists())
            || self.repo.commondir().join("info/attributes").exists()
            || self.repo.workdir().is_some_and(|w| w.join(".gitattributes").exists())
            || index.iter().any(|e| e.path.ends_with(b".gitattributes"));
        let crlf = text("core.autocrlf")
            .is_some_and(|v| matches!(v.to_ascii_lowercase().as_str(), "true" | "input" | "yes" | "on" | "1"));
        Rules { attributes, crlf }
    }

    /// Are there `.gitattributes`, or can every file be treated alike?
    pub(super) fn has_rules(&self) -> bool {
        if self.file_rules.get().is_none() {
            let rules = self.repo.index().ok().map(|i| self.rules(&i));
            self.file_rules.set(rules);
        }
        self.file_rules.get().is_none_or(|r| r.attributes)
    }

    /// A file on disk as git would store it.
    pub(super) fn stored(&self, full: &Path, path: &str) -> Result<Vec<u8>, Why> {
        let rules = self.file_rules.get().unwrap_or(Rules { attributes: true, crlf: true });
        let was = self.repo.index().ok().and_then(|i| i.get_path(Path::new(path), 0)).map(|e| e.id);
        self.stored_as(full, was, rules)
    }

    fn stored_as(&self, full: &Path, was: Option<Oid>, rules: Rules) -> Result<Vec<u8>, Why> {
        let meta = std::fs::symlink_metadata(full).map_err(|_| Why::Unreadable)?;
        if meta.is_symlink() {
            let to = std::fs::read_link(full).map_err(|_| Why::Unreadable)?;
            return Ok(to.to_string_lossy().replace('\\', "/").into_bytes());
        }
        if meta.len() > BIG_FILE {
            return Err(Why::Big);
        }
        if rules.attributes {
            if !self.in_memory() {
                return Err(Why::Unreadable);
            }
            let id = self.repo.blob_path(full).map_err(|_| Why::Unreadable)?;
            return Ok(self.repo.find_blob(id).map_err(|_| Why::Unreadable)?.content().to_vec());
        }
        let data = std::fs::read(full).map_err(|_| Why::Unreadable)?;
        if !rules.crlf || !data.windows(2).any(|w| w == b"\r\n") || !is_text(&data) {
            return Ok(data);
        }
        // Stored with these line endings before: they stay.
        let kept = was.and_then(|id| self.repo.find_blob(id).ok());
        if kept.is_some_and(|b| b.content().contains(&b'\r')) {
            return Ok(data);
        }
        Ok(without_cr(&data))
    }

    /// Everything on disk that is not as in `index`.
    pub(super) fn disk(&self, index: &Index) -> Result<Disk> {
        let root = self.repo.workdir().ok_or_else(|| anyhow!("This repository has no folder with files"))?;
        let config = self.repo.config().and_then(|mut c| c.snapshot());
        let flag = |k: &str| config.as_ref().ok().and_then(|c| c.get_bool(k).ok());
        let any_case = flag("core.ignorecase").unwrap_or(false);
        let modes = cfg!(unix) && flag("core.filemode").unwrap_or(true);
        let key = |p: &str| if any_case { p.to_lowercase() } else { p.to_string() };
        let rules = self.rules(index);
        self.file_rules.set(Some(rules));

        let mut tracked: HashMap<String, IndexEntry> = HashMap::new();
        let mut parents: HashSet<String> = HashSet::new();
        for e in index.iter() {
            let path = String::from_utf8_lossy(&e.path).to_string();
            let mut at = path.as_str();
            while let Some((up, _)) = at.rsplit_once('/') {
                if !parents.insert(key(up)) {
                    break;
                }
                at = up;
            }
            tracked.insert(key(&path), e);
        }

        // One walk over the folders git knows. Reading a folder gives size and time of its files.
        let mut there: HashMap<String, Stamp> = HashMap::new();
        let (mut new_files, mut new_folders, mut repositories) = (Vec::new(), Vec::new(), Vec::new());
        let mut ignores = DefaultHasher::new();
        for extra in [self.repo.commondir().join("info/exclude"), root.join(".gitignore")] {
            std::fs::metadata(extra)
                .ok()
                .map(|m| (m.len(), nanos(m.modified().unwrap_or(UNIX_EPOCH))))
                .hash(&mut ignores);
        }
        let mut todo = vec![String::new()];
        while let Some(dir) = todo.pop() {
            let Ok(list) = std::fs::read_dir(root.join(&dir)) else { continue };
            for e in list.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.eq_ignore_ascii_case(".git") {
                    continue;
                }
                let path = if dir.is_empty() { name } else { format!("{dir}/{name}") };
                let (Ok(kind), k) = (e.file_type(), key(&path)) else { continue };
                if kind.is_dir() {
                    if parents.contains(&k) {
                        todo.push(path);
                    } else if tracked.get(&k).is_none_or(|e| e.mode != MODULE) {
                        new_folders.push(path);
                    }
                    continue;
                }
                let Ok(meta) = e.metadata() else { continue };
                let stamp = Stamp::of(&meta);
                if path.ends_with(".gitignore") {
                    (&path, stamp.size, stamp.time).hash(&mut ignores);
                }
                if tracked.contains_key(&k) {
                    there.insert(k, stamp);
                } else {
                    new_files.push((path, stamp));
                }
            }
        }

        let ignores = ignores.finish();
        let mut said =
            locked(&IGNORED, |m: &mut Ignored| m.remove(root)).filter(|(s, _)| *s == ignores).unwrap_or_default().1;
        let mut ignored = |p: &str| {
            *said.entry(p.to_string()).or_insert_with(|| self.repo.status_should_ignore(Path::new(p)).unwrap_or(false))
        };
        new_files.retain(|(p, _)| !ignored(p));
        new_folders.retain(|p| !ignored(&format!("{p}/")));
        locked(&IGNORED, |m| m.insert(root.to_path_buf(), (ignores, said)));

        // Files whose time or size is not the known one have to be read.
        let written = self.repo.path().join("index").metadata().ok().and_then(|m| m.modified().ok()).map(nanos);
        let mut out: Vec<(String, Found)> = Vec::new();
        let mut read: Vec<ToRead> = Vec::new();
        for (k, e) in &tracked {
            let path = String::from_utf8_lossy(&e.path).to_string();
            // Told by the user or by a partial checkout that this file is not to be looked at.
            if e.flags & 0x8000 != 0 || e.flags_extended & 0x4000 != 0 {
                continue;
            }
            if e.mode == MODULE {
                let now = Repository::open(root.join(&path)).ok().and_then(|r| r.head().ok()?.target());
                if let Some(id) = now.filter(|id| *id != e.id) {
                    out.push((path, Found::Module(id)));
                }
                continue;
            }
            let Some(s) = there.get(k) else {
                out.push((path, Found::Gone));
                continue;
            };
            let mode = mode_of(s, modes, Some(e.mode));
            // Saved in the same moment the index was written: time and size prove nothing.
            let time = e.mtime.seconds() as i128 * 1_000_000_000 + e.mtime.nanoseconds() as i128;
            let sure = written.is_none_or(|w| time < w - w.rem_euclid(1_000_000_000));
            let conflict = (e.flags >> 12) & 3 != 0;
            if !(s.is(e) && sure && mode == e.mode && !conflict) {
                read.push((path, *s, (!conflict).then_some((e.id, e.mode))));
            }
        }
        read.extend(new_files.into_iter().map(|(p, s)| (p, s, None)));
        out.extend(self.identify(root, read, rules, modes));
        out.sort_by(|a, b| a.0.cmp(&b.0));

        let mut folders = Vec::new();
        new_folders.sort();
        new_folders.retain(|f| {
            let own = root.join(f).join(".git").exists();
            if own {
                repositories.push(format!("{f}/"));
            }
            !own
        });
        for (folder, files, inner) in self.inside_new(&new_folders)? {
            let stamp = |p: &String| Some(Stamp::of(&std::fs::symlink_metadata(root.join(p)).ok()?));
            let many = files.len() > work::MANY && !self.opened(&folder);
            let list = if many {
                files.into_iter().map(|p| (p, Found::Closed(Why::Many))).collect()
            } else {
                let read = files.into_iter().filter_map(|p| stamp(&p).map(|s| (p, s, None))).collect();
                self.identify(root, read, rules, modes)
            };
            folders.push((folder, list, inner));
        }
        Ok(Disk { files: out, folders, repositories })
    }

    /// Files and repositories inside new folders. Folders with nothing in them are left out.
    fn inside_new(&self, folders: &[String]) -> Result<Vec<NewFolder<String>>> {
        if folders.is_empty() {
            return Ok(Vec::new());
        }
        let mut o = StatusOptions::new();
        o.include_untracked(true).recurse_untracked_dirs(true).disable_pathspec_match(true).update_index(false);
        folders.iter().for_each(|f| {
            o.pathspec(f);
        });
        let mut found: std::collections::BTreeMap<String, (Vec<String>, Vec<String>)> = Default::default();
        let known: HashSet<&str> = folders.iter().map(String::as_str).collect();
        for e in self.repo.statuses(Some(&mut o))?.iter() {
            let path = String::from_utf8_lossy(e.path_bytes()).to_string();
            let own = path.match_indices('/').map(|(i, _)| &path[..i]).find(|p| known.contains(p));
            let Some(own) = own.map(str::to_string) else { continue };
            let slot = found.entry(format!("{own}/")).or_default();
            if path.ends_with('/') {
                slot.1.push(path)
            } else {
                slot.0.push(path)
            }
        }
        Ok(found.into_iter().map(|(f, (a, b))| (f, a, b)).collect())
    }

    /// Reads files, unless they are known. Those that are as before are left out.
    fn identify(&self, root: &Path, files: Vec<ToRead>, rules: Rules, modes: bool) -> Vec<(String, Found)> {
        let known: Vec<Option<Oid>> = locked(&KNOWN, |k: &mut Known| {
            let get = |(p, s, _): &(String, Stamp, _)| {
                let (size, time, r, id) = k.get(&root.join(p))?;
                (*size == s.size && *time == s.time && *r == rules).then_some(*id)
            };
            files.iter().map(get).collect()
        });
        let read = |repo: &Repo, i: usize| -> Result<Oid, Why> {
            let (path, _, was) = &files[i];
            let data = repo.stored_as(&root.join(path), was.map(|w| w.0), rules)?;
            Oid::hash_object(ObjectType::Blob, &data).map_err(|_| Why::Unreadable)
        };
        let todo: Vec<usize> = (0..files.len()).filter(|i| known[*i].is_none()).collect();
        let mut new: HashMap<usize, Result<Oid, Why>> = HashMap::new();
        let threads = std::thread::available_parallelism().map(|t| t.get() / 2).unwrap_or(1).clamp(1, 8);
        if todo.len() < 64 || threads == 1 {
            new.extend(todo.iter().map(|i| (*i, read(self, *i))));
        } else {
            let git = self.repo.path();
            std::thread::scope(|s| {
                let jobs: Vec<_> = todo
                    .chunks(todo.len().div_ceil(threads))
                    .map(|part| {
                        s.spawn(move || {
                            let Ok(repo) = Repository::open(git).map(Repo::from) else { return Vec::new() };
                            part.iter().map(|i| (*i, read(&repo, *i))).collect()
                        })
                    })
                    .collect();
                new.extend(jobs.into_iter().flat_map(|j| j.join().unwrap_or_default()));
            });
        }
        // A file saved this very moment can be saved again without a new time.
        let old_enough = nanos(SystemTime::now()) - 2_000_000_000;
        locked(&KNOWN, |k: &mut Known| {
            if k.len() > 200_000 {
                k.clear();
            }
            for (i, id) in &new {
                let (path, s, _) = &files[*i];
                if let (Ok(id), true) = (id, s.time < old_enough) {
                    k.insert(root.join(path), (s.size, s.time, rules, *id));
                }
            }
        });
        let mut out = Vec::new();
        for (i, (path, s, was)) in files.into_iter().enumerate() {
            let mode = mode_of(&s, modes, was.map(|w| w.1));
            match known[i].map(Ok).or_else(|| new.remove(&i)).unwrap_or(Err(Why::Unreadable)) {
                Ok(id) if was == Some((id, mode)) => {}
                Ok(id) => out.push((path, Found::File { id, mode })),
                Err(why) => out.push((path, Found::Closed(why))),
            }
        }
        out
    }
}

fn mode_of(s: &Stamp, modes: bool, was: Option<u32>) -> u32 {
    if s.link {
        return LINK;
    }
    if modes {
        return if s.runs { RUNS } else { 0o100644 };
    }
    // This disk does not know which files can be run, or has links as plain files.
    was.filter(|m| matches!(*m, RUNS | LINK)).unwrap_or(0o100644)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Our own reading of a file has to give what libgit2 gives, else a file shows as changed
    /// that is not.
    #[test]
    fn files_are_stored_as_git_stores_them() {
        let dir = tempfile::TempDir::new().unwrap();
        let p = dir.path();
        let raw = Repository::init(p).unwrap();
        raw.config().unwrap().set_str("core.autocrlf", "true").unwrap();
        let repo = Repo::from(Repository::open(p).unwrap());
        let odd: Vec<u8> = (0..400).map(|i| if i % 3 == 0 { 1 } else { b'a' }).chain(*b"\r\n").collect();
        let cases: Vec<&[u8]> = vec![
            b"",
            b"one\ntwo\n",
            b"one\r\ntwo\r\n",
            b"one\r\ntwo\n",
            b"one\rtwo\r\n",
            b"zero\0\r\n",
            b"end\r\n\x1a",
            b"tab\t\r\n",
            &odd,
        ];
        for data in cases {
            let f = p.join("f");
            std::fs::write(&f, data).unwrap();
            let ours = repo.stored_as(&f, None, Rules { attributes: false, crlf: true }).unwrap();
            let git = raw.blob_path(&f).unwrap();
            assert_eq!(Oid::hash_object(ObjectType::Blob, &ours).unwrap(), git, "{:?}", String::from_utf8_lossy(data));
        }
    }
}
