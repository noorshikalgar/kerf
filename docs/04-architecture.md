# Kerf — Architecture

## Stack
| Concern | Choice | Why |
|---|---|---|
| UI | `gpui` (Zed's GPU UI framework, crates.io) | Native, GPU text, `uniform_list` virtualization, Zed look |
| Git | `git2` (libgit2), `default-features = false` | Merge-base, revwalk, tree-to-tree diff, rename detection; no OpenSSL (local only) |
| Syntax | `syntect` (default-fancy off, onig-free `regex-fancy`) | Mature grammars, per-line incremental state |
| Diff (intra-line) | `similar` | Word/char-level diff for changed line pairs |
| State | `serde` + `serde_json` in `state.json` in the settings folder of the system | Recents, last range, toggles |

## Modules (deep modules, thin seams)
```
src/
  main.rs            start: fonts, theme, window, what the command line means
  theme.rs           every colour, one palette per theme
  git/               no UI, tested on real temporary projects
    mod.rs model.rs  open, branches, ranges, commits, the diff of a file
    work.rs disk.rs  what is not committed, read from disk
  diff.rs align.rs   rows for one column and two, changed words
  highlight.rs       syntax colours
  text_file.rs       reading any text file: encodings, line ends
  ui/
    app.rs           the window: state, keys, work in the background
    frame.rs         top row, boxes, bottom bar
    sidebar.rs       files and commits
    diff_view.rs     the diff
    review.rs        marks: read, changed since
    sheet.rs find.rs choosing a side, finding, commands
    compare.rs editor.rs scratch.rs   two files, two texts
    work.rs          following the disk
```
The `git` module is the one test seam: a temp repo is built with `git2` in tests; every scenario in PRD §6–7 that doesn't need pixels is asserted there.

## Threading
- UI thread owns state. Every git/diff call runs on `cx.background_executor()`.
- Each request carries a **generation** number; results with a stale generation are dropped (cancel-by-supersede).
- `git2::Repository` is opened per job (cheap) — no cross-thread sharing.

## Large-file strategy
1. Blob sizes checked first (`odb` header read) → over threshold → gate, no content loaded.
2. Diff produced as compact line records: `(kind, old_no, new_no, byte_range)` into one shared `Arc<str>` buffer — no per-line `String`.
3. Render with `uniform_list`: only visible rows (≈60) are shaped per frame.
4. Lines > 10k chars truncated at render time with an expand marker.
5. Syntax highlighting computed lazily in background in chunks; rows render plain until their chunk is ready. Skipped entirely > 50k lines.
6. Generated files (lockfiles, `*.min.*`, `dist/`) start collapsed.

## Read-only guarantee
Kerf never calls anything that writes refs, index or working tree.

What is not committed (`src/git/work.rs`, `src/git/disk.rs`) becomes git objects in memory only, so it is compared, searched and marked like a commit. `disk.rs` finds changed files itself: libgit2's status looks up line-ending rules per changed file at every look (22 s for 5,000 files, 0.07 s here). `real_projects_give_what_git_status_gives` checks it against `git status` on real repositories.
