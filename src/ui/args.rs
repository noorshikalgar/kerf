//! What `kerf …` in a terminal means. A name that is not there is said, never passed over.

use super::app::Side;
use super::scratch::Missing;
use super::Launch;
use std::path::{Path, PathBuf};

pub fn launch(args: &[PathBuf]) -> Launch {
    let full = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let show = |p: &Path| p.display().to_string();
    match args {
        [] => Launch::Default,
        [p] if p.is_dir() => Launch::Repo(full(p)),
        [p] if p.is_file() => Launch::Named([Some(full(p)), None], None),
        [p] => Launch::Say(match near(p) {
            Some(n) => format!("{} is not there. Did you mean {}?", show(p), show(&n)),
            None => format!("{} is not there", show(p)),
        }),
        [a, b, ..] => {
            // Like `diff`: a file and a folder means the file of that name in the folder.
            let inside = |dir: &Path, file: &Path| file.file_name().map(|n| dir.join(n)).filter(|_| dir.is_dir());
            let (a, b) = match (a.is_file(), b.is_file()) {
                (true, false) => (a.clone(), inside(b, a).unwrap_or_else(|| b.clone())),
                (false, true) => (inside(a, b).unwrap_or_else(|| a.clone()), b.clone()),
                _ => (a.clone(), b.clone()),
            };
            // The file on the other side is not what was meant.
            let gone = |side, p: &Path, other: &Path| {
                let near = near(p).map(|n| full(&n)).filter(|n| *n != full(other));
                Some(Missing { side, name: show(p), near })
            };
            match (a.is_file(), b.is_file()) {
                (true, true) => Launch::Files(full(&a), full(&b)),
                (true, false) => Launch::Named([Some(full(&a)), None], gone(Side::Right, &b, &a)),
                (false, true) => Launch::Named([None, Some(full(&b))], gone(Side::Left, &a, &b)),
                _ if a.is_dir() && b.is_dir() => {
                    Launch::Say("Two folders can not be compared yet. Give two files, or one repository".into())
                }
                _ => Launch::Say(format!("{} and {} are not there", show(&a), show(&b))),
            }
        }
    }
}

/// The file beside it whose name is almost the same.
fn near(path: &Path) -> Option<PathBuf> {
    let want = path.file_name()?.to_string_lossy().to_lowercase();
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let close = |e: &std::fs::DirEntry| {
        let name = e.file_name().to_string_lossy().to_lowercase();
        similar::TextDiff::from_chars(want.as_str(), name.as_str()).ratio()
    };
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| e.path().is_file())
        .map(|e| (close(&e), e))
        .filter(|(r, _)| *r > 0.75)
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, e)| path.with_file_name(e.file_name()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_that_is_not_there_is_said() {
        let dir = tempfile::TempDir::new().unwrap();
        let at = |n: &str| dir.path().join(n);
        for n in [".env", ".env.example", "far.txt"] {
            std::fs::write(at(n), "x").unwrap();
        }
        let full = |n: &str| at(n).canonicalize().unwrap();
        match launch(&[at(".env.exmaple"), at(".env")]) {
            Launch::Named([None, Some(b)], Some(m)) => {
                assert_eq!((b, m.near), (full(".env"), Some(full(".env.example"))));
                assert!(m.side == Side::Left && m.name.ends_with(".env.exmaple"));
            }
            _ => panic!("the other file opens"),
        }
        assert!(matches!(launch(&[at(".env")]), Launch::Named([Some(_), None], None)));
        assert!(matches!(launch(&[at(".env"), at("far.txt")]), Launch::Files(..)));
        assert!(matches!(launch(&[at("nothing"), at("else")]), Launch::Say(_)));
        assert!(matches!(launch(&[at("fat.txt")]), Launch::Say(s) if s.contains("Did you mean")));
        assert!(matches!(launch(&[at("zzz")]), Launch::Say(s) if !s.contains("Did you mean")));
    }

    #[test]
    fn folders_are_repositories_or_hold_the_other_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let (one, two) = (dir.path().join("one"), dir.path().join("two"));
        for d in [&one, &two] {
            std::fs::create_dir(d).unwrap();
            std::fs::write(d.join("a.txt"), "x").unwrap();
        }
        assert!(matches!(launch(&[]), Launch::Default));
        assert!(matches!(launch(std::slice::from_ref(&one)), Launch::Repo(_)));
        assert!(matches!(launch(&[one.join("a.txt"), two.clone()]), Launch::Files(_, b) if b.ends_with("two/a.txt")));
        assert!(matches!(launch(&[one, two]), Launch::Say(_)));
    }
}
