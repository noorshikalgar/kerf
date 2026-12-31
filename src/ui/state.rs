//! Persisted session state: recents, last range per repo, view toggles.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Persisted {
    #[serde(default)]
    pub recents: Vec<PathBuf>,
    #[serde(default)]
    pub last_repo: Option<PathBuf>,
    /// repo path → (base, compare)
    #[serde(default)]
    pub ranges: HashMap<String, (String, String)>,
    #[serde(default)]
    pub split: bool,
    #[serde(default)]
    pub ignore_ws: bool,
    #[serde(default = "yes")]
    pub tree: bool,
    #[serde(default)]
    pub sidebar_w: Option<f32>,
    /// Theme key (`theme::ThemeId::key`).
    #[serde(default)]
    pub theme: Option<String>,
    #[serde(default)]
    pub wrap: bool,
    /// Two files or texts: show every line, not only the changes.
    #[serde(default)]
    pub compare_all: bool,
    /// Two files or texts: do not wrap long lines.
    #[serde(default)]
    pub compare_long: bool,
    #[serde(default)]
    pub split_ratio: Option<f32>,
    /// Version of the look this file was last used with (see `LOOK`).
    #[serde(default)]
    pub look: u32,
    /// Parts of the screen the user switched off (View list, `,`).
    #[serde(default)]
    pub hide: Hidden,
    /// Show a commit's whole message instead of only its first line.
    #[serde(default)]
    pub full_msg: bool,
    /// Commits newest first (default: oldest first, the order the work was done in).
    #[serde(default)]
    pub newest_first: bool,
    /// repo path → (files reviewed, files to review) of the last range, for the start page.
    #[serde(default)]
    pub progress: HashMap<String, (usize, usize)>,
    /// repo path → when it was last opened, to list repositories and compares together.
    #[serde(default)]
    pub opened: HashMap<String, u64>,
    /// Two files compared before, latest first. Only where they are, never what is in them.
    #[serde(default)]
    pub pairs: Vec<Pair>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pair {
    pub left: PathBuf,
    pub right: PathBuf,
    pub at: u64,
    /// Number of changes when it was last on screen.
    #[serde(default)]
    pub changes: Option<usize>,
}

/// Milliseconds since 1970, and never the same twice, so "latest first" has no ties.
pub fn now() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64);
    let t = t.unwrap_or(0);
    let mut last = LAST.load(Ordering::SeqCst);
    loop {
        let next = t.max(last + 1);
        match LAST.compare_exchange(last, next, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return next,
            Err(newer) => last = newer,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Hidden {
    pub side: bool,
    pub files: bool,
    pub commits: bool,
    pub reviewed: bool,
    pub quiet: bool,
    pub map: bool,
    pub numbers: bool,
    pub keys: bool,
}

/// 1 = the terminal look. Files written before it get the new default colours once.
const LOOK: u32 = 1;

fn yes() -> bool {
    true
}

/// One spelling per folder: Windows' long-path prefix goes, slashes are the system's own. Without
/// this the same repository is listed twice in the recent list.
pub fn clean_path(p: &Path) -> PathBuf {
    if !cfg!(windows) {
        return p.to_path_buf();
    }
    let s = p.display().to_string().replace('/', "\\");
    let s = match s.strip_prefix(r"\\?\UNC\") {
        Some(rest) => format!(r"\\{rest}"),
        None => s.strip_prefix(r"\\?\").unwrap_or(&s).to_string(),
    };
    let trimmed = s.trim_end_matches('\\');
    // Keep the slash of a drive root: "C:" alone means something else.
    PathBuf::from(if trimmed.ends_with(':') { format!("{trimmed}\\") } else { trimmed.to_string() })
}

/// `KERF_STATE_DIR` overrides the location (tests use a temp dir so they never touch the
/// user's real state).
pub fn file(name: &str) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("KERF_STATE_DIR") {
        return Some(PathBuf::from(dir).join(name));
    }
    Some(config_dir()?.join("kerf").join(name))
}

/// Per-OS config location: `~/Library/Application Support` (macOS), `%APPDATA%` (Windows),
/// `$XDG_CONFIG_HOME` or `~/.config` (Linux and others).
fn config_dir() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if cfg!(target_os = "macos") {
        Some(env("HOME")?.join("Library/Application Support"))
    } else if cfg!(windows) {
        env("APPDATA")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| Some(env("HOME")?.join(".config")))
    }
}

impl Persisted {
    pub fn load() -> Self {
        // Unit tests always start from defaults: no shared state between parallel tests.
        if cfg!(test) {
            return Self { tree: true, look: LOOK, ..Default::default() };
        }
        file("state.json")
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|b| serde_json::from_slice::<Self>(&b).ok())
            .unwrap_or_else(|| Self { tree: true, ..Default::default() })
            .upgraded()
    }

    /// Brings a file from an older version up to date: one spelling per path, and the new
    /// default colours the first time the terminal look runs.
    fn upgraded(mut self) -> Self {
        let mut seen = std::collections::HashSet::new();
        self.recents = self.recents.iter().map(|p| clean_path(p)).filter(|p| seen.insert(p.clone())).collect();
        self.last_repo = self.last_repo.map(|p| clean_path(&p));
        self.ranges =
            self.ranges.into_iter().map(|(k, v)| (clean_path(Path::new(&k)).display().to_string(), v)).collect();
        if self.look < LOOK {
            self.look = LOOK;
            self.theme = None;
            self.sidebar_w = None;
        }
        self
    }

    pub fn save(&self) {
        if cfg!(test) {
            return;
        }
        let Some(f) = file("state.json") else { return };
        if let Some(dir) = f.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(json) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(f, json);
        }
    }

    pub fn push_recent(&mut self, path: PathBuf) {
        self.recents.retain(|p| p != &path);
        self.recents.insert(0, path.clone());
        self.recents.truncate(12);
        self.opened.insert(path.display().to_string(), now());
        let recents = &self.recents;
        self.opened.retain(|k, _| recents.iter().any(|p| p.display().to_string() == *k));
        self.last_repo = Some(path);
    }

    /// The two files, whichever way round.
    pub fn forget_pair(&mut self, left: &Path, right: &Path) {
        self.pairs.retain(|p| (p.left != left || p.right != right) && (p.left != right || p.right != left));
    }

    pub fn push_pair(&mut self, left: PathBuf, right: PathBuf, changes: Option<usize>) {
        self.forget_pair(&left, &right);
        self.pairs.insert(0, Pair { left, right, at: now(), changes });
        self.pairs.truncate(12);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_state_file_loads_and_is_upgraded_once() {
        let old = r#"{"theme":"black-metal","tree":true,"sidebar_w":300.0,"wrap":true}"#;
        let s = serde_json::from_str::<Persisted>(old).unwrap().upgraded();
        assert_eq!((s.theme.clone(), s.sidebar_w, s.wrap), (None, None, true));
        assert!(!s.hide.files && !s.hide.side, "nothing is hidden by default");
        // A colour picked afterwards stays.
        let s = Persisted { theme: Some("ice".into()), ..s }.upgraded();
        assert_eq!(s.theme.as_deref(), Some("ice"));
    }

    #[test]
    fn two_files_are_listed_once_whichever_way_round() {
        let mut s = Persisted::default();
        s.push_pair("a".into(), "b".into(), Some(2));
        s.push_pair("a".into(), "c".into(), None);
        s.push_pair("b".into(), "a".into(), Some(2));
        let names: Vec<_> = s.pairs.iter().map(|p| (p.left.to_str().unwrap(), p.right.to_str().unwrap())).collect();
        assert_eq!(names, [("b", "a"), ("a", "c")]);
        assert!(s.pairs[0].at > s.pairs[1].at);
    }

    #[cfg(windows)]
    #[test]
    fn one_folder_has_one_spelling() {
        let clean = |s: &str| clean_path(Path::new(s)).display().to_string();
        assert_eq!(clean(r"\\?\E:\projects\kerf"), r"E:\projects\kerf");
        assert_eq!(clean("E:/projects/kerf/"), r"E:\projects\kerf");
        assert_eq!(clean(r"\\?\C:\"), r"C:\");
        assert_eq!(clean(r"\\?\UNC\nas\code"), r"\\nas\code");
        let s = Persisted { recents: vec![r"\\?\E:\a".into(), r"E:\a".into(), r"E:\b".into()], ..Default::default() };
        assert_eq!(s.upgraded().recents.len(), 2);
    }
}
