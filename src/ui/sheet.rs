//! Lists that open from the bottom line: choose a side (with a preview of what you would get),
//! run a command, switch repository. All three look and work the same.

use super::app::{commit_label, fuzzy, Input, Kerf, PickItem, Which};
use super::frame::typed;
use super::one_line::one;
use super::widgets::{self, age, boxed, counts, el, plural, section};
use super::*;
use crate::git::{short_sha, RefKind, Repo};
use crate::theme;
use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight, HighlightStyle, Window};

const MAX_SHOWN: usize = 200;

/// One row, whatever the list is about.
pub struct SheetRow {
    /// Heading printed above the first row of each group.
    pub group: &'static str,
    pub main: String,
    /// Matched characters of `main`.
    pub hits: Vec<usize>,
    pub note: String,
    pub end: String,
    pub faded: bool,
}

/// What the comparison would hold if the selected row were chosen.
pub struct Preview {
    key: String,
    state: Result<Option<Sum>, String>,
}

struct Sum {
    files: usize,
    add: u64,
    del: u64,
    ahead: usize,
    behind: usize,
    same: bool,
}

/// `kind`: where a click on row `n` goes.
type Click = fn(&mut Kerf, usize, &mut Window, &mut Context<Kerf>);

impl Kerf {
    #[allow(clippy::too_many_arguments)]
    fn sheet(
        &self,
        title: &'static str,
        rows: Vec<SheetRow>,
        selected: usize,
        query: &str,
        hint: &'static str,
        empty: &'static str,
        extra: Option<AnyElement>,
        click: Click,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let more = rows.len().saturating_sub(MAX_SHOWN);
        let selected = selected.min(rows.len().saturating_sub(1));
        let none = rows.is_empty();
        let mut group = "";
        let list = rows.into_iter().take(MAX_SHOWN).enumerate().map(|(n, r)| {
            let heading = (r.group != group && !r.group.is_empty()).then(|| section(r.group));
            group = r.group;
            let on = n == selected;
            let hl: Vec<_> = r
                .hits
                .iter()
                .filter_map(|&ci| {
                    let (b, c) = r.main.char_indices().nth(ci)?;
                    let color = if on { theme::on() } else { theme::frost() };
                    let style = HighlightStyle {
                        color: Some(color),
                        font_weight: Some(FontWeight::BOLD),
                        ..Default::default()
                    };
                    Some((b..b + c.len_utf8(), style))
                })
                .collect();
            let c = |c: gpui::Hsla| if on { theme::on() } else { c };
            // Heading and row scroll as one, so the first row of a group never hides its heading.
            div().flex_none().flex().flex_col().children(heading).child(
                div()
                    .id(("sheet-row", n))
                    .h(px(26.))
                    .px(theme::PAD)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .when(on, |d| d.bg(theme::frost()))
                    .when(!on, |d| d.hover(|s| s.bg(theme::ash())))
                    .text_color(c(theme::body()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        click(this, n, window, cx)
                    }))
                    .child(
                        el().max_w(gpui::relative(0.7))
                            .flex_shrink()
                            .text_color(c(if r.faded { theme::mute() } else { theme::bone() }))
                            .child(one(r.main).with_highlights(hl)),
                    )
                    .child(el().flex_1().text_color(c(theme::mute())).child(one(r.note)))
                    .child(div().flex_none().text_color(c(theme::mute())).child(r.end)),
            )
        });
        let list: Vec<_> = list.collect();
        boxed(true)
            .id("sheet")
            .absolute()
            .left(theme::PAD)
            .bottom(px(16.))
            .w(px(860.))
            .max_w(gpui::relative(0.97))
            .h(px(460.))
            .max_h(gpui::relative(0.85))
            .shadow_lg()
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .id("sheet-list")
                    .flex_1()
                    .min_h_0()
                    .mt(px(12.))
                    .overflow_y_scroll()
                    .track_scroll(&self.sheet_scroll)
                    .flex()
                    .flex_col()
                    .children(list)
                    .when(none, |d| d.child(div().px(theme::PAD).py(px(6.)).text_color(theme::mute()).child(empty)))
                    .when(more > 0, |d| {
                        d.child(
                            div()
                                .px(theme::PAD)
                                .py(px(6.))
                                .text_color(theme::mute())
                                .child(format!("{more} more, type to narrow the list")),
                        )
                    }),
            )
            .children(extra)
            .child(
                div()
                    .flex_none()
                    .h(px(42.))
                    .px(theme::PAD)
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .border_t_1()
                    .border_color(theme::line())
                    .text_size(theme::TEXT_TITLE)
                    .child(div().font_weight(FontWeight::BOLD).text_color(theme::frost()).child("›"))
                    .child(typed(query, hint, true)),
            )
            .child(widgets::on_top().text_color(theme::frost()).child(title))
            .into_any_element()
    }

    // ───────────────────────────── a side ─────────────────────────────

    pub fn render_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let p = self.picker.as_ref()?;
        let grouped = p.query.is_empty();
        let now = match p.which {
            Which::Base => self.base.clone(),
            Which::Compare => self.compare.clone(),
        };
        let rows = self
            .picker_matches()
            .into_iter()
            .map(|(item, hits)| match item {
                PickItem::Ref(i) => {
                    let r = &self.refs[i];
                    let mut note = if r.is_head { "checked out  ".to_string() } else { String::new() };
                    if now.as_deref() == Some(r.name.as_str()) {
                        note.push_str("chosen now  ");
                    }
                    note.push_str(&r.summary);
                    SheetRow {
                        group: match r.kind {
                            _ if !grouped => "",
                            RefKind::Local => "branches",
                            RefKind::Remote => "branches on the server",
                            RefKind::Tag => "tags",
                        },
                        main: r.name.clone(),
                        hits,
                        note,
                        end: format!("{}  {:>4}", short_sha(r.target), age(r.time)),
                        faded: false,
                    }
                }
                PickItem::Folder(i) => {
                    let f = &self.folders[i];
                    let mut note = f.title.clone();
                    match &f.branch {
                        _ if i == 0 => note.push_str(", this folder"),
                        Some(b) => note.push_str(&format!(", on {b}")),
                        None => {}
                    }
                    if now.as_deref() == Some(f.name.as_str()) {
                        note.push_str("  chosen now");
                    }
                    SheetRow {
                        group: if grouped { "your folders" } else { "" },
                        main: "not committed".into(),
                        hits,
                        note,
                        end: super::work::work_size(f),
                        faded: f.clean(),
                    }
                }
                PickItem::Commit(i) => {
                    let c = &self.commits[i];
                    SheetRow {
                        group: if grouped { "latest commits" } else { "" },
                        main: commit_label(c),
                        hits,
                        note: String::new(),
                        end: format!("{}  {:>4}", c.author, age(c.time)),
                        faded: false,
                    }
                }
                PickItem::Raw(q) => {
                    SheetRow { group: "", main: q, hits, note: "use as typed".into(), end: String::new(), faded: false }
                }
            })
            .collect();
        let title = match p.which {
            Which::Base => "base: compare against",
            Which::Compare => "compare: the side with new work",
        };
        Some(self.sheet(
            title,
            rows,
            p.selected,
            &p.query,
            "branch, tag, commit or HEAD~2",
            "Nothing with that name. Try a branch, a tag, a commit or HEAD~2",
            self.render_preview(p.which),
            |this, n, _, cx| {
                if let Some((item, _)) = this.picker_matches().get(n).cloned() {
                    this.pick(item, cx);
                }
            },
            cx,
        ))
    }

    fn picked_value(&self) -> Option<(Which, String)> {
        let p = self.picker.as_ref()?;
        let (item, _) = self.picker_matches().get(p.selected)?.clone();
        Some((
            p.which,
            match item {
                PickItem::Ref(i) => self.refs.get(i)?.name.clone(),
                PickItem::Commit(i) => self.commits.get(i)?.oid.to_string(),
                PickItem::Folder(i) => self.folders.get(i)?.name.clone(),
                PickItem::Raw(s) => s,
            },
        ))
    }

    /// Works out, in the background, what choosing the selected row would compare.
    pub fn update_preview(&mut self, cx: &mut Context<Self>) {
        let (Some(repo), Some((which, value))) = (self.repo_path.clone(), self.picked_value()) else {
            self.preview = None;
            return;
        };
        let (base, compare) = self.sides_with(which, value);
        let (Some(base), Some(compare)) = (base, compare) else {
            self.preview = None;
            return;
        };
        let key = format!("{base}...{compare}");
        if self.preview.as_ref().is_some_and(|p| p.key == key) {
            return;
        }
        self.preview = Some(Preview { key: key.clone(), state: Ok(None) });
        let spec = self.spec_of(base, compare);
        self.preview_task = Some(cx.spawn(async move |this, cx| {
            // Holding an arrow key must not start a comparison per row.
            cx.background_executor().timer(std::time::Duration::from_millis(90)).await;
            let state = cx
                .background_executor()
                .spawn(async move {
                    let repo = Repo::open(&repo)?;
                    let cmp = repo.compare(&spec)?;
                    let files = repo.changes(cmp.source)?;
                    anyhow::Ok(Sum {
                        files: files.len(),
                        add: files.iter().filter_map(|c| c.additions).map(u64::from).sum(),
                        del: files.iter().filter_map(|c| c.deletions).map(u64::from).sum(),
                        ahead: cmp.ahead.len(),
                        behind: cmp.behind.len(),
                        same: cmp.identical(),
                    })
                })
                .await
                .map(Some)
                .map_err(|e| e.to_string());
            this.update(cx, |this, cx| {
                if this.preview.as_ref().is_some_and(|p| p.key == key) {
                    this.preview = Some(Preview { key, state });
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    fn render_preview(&self, which: Which) -> Option<AnyElement> {
        let (_, value) = self.picked_value()?;
        let name = |v: Option<&String>| v.map(|v| self.display_ref(v)).unwrap_or_else(|| "?".into());
        let (base, compare) = self.sides_with(which, value);
        // From the last commit to the folder there is no commit to count.
        let count = base.as_deref() != Some(crate::git::work::HEAD);
        let (base, compare) = (name(base.as_ref()), name(compare.as_ref()));
        let end: AnyElement = match self.preview.as_ref().map(|p| &p.state) {
            None => div().into_any_element(),
            Some(Err(_)) => div().text_color(theme::del_fg()).child("no such commit").into_any_element(),
            Some(Ok(None)) => widgets::spinner().into_any_element(),
            Some(Ok(Some(s))) if s.same => div().child("same commit, nothing to read").into_any_element(),
            Some(Ok(Some(s))) => div()
                .flex()
                .flex_none()
                .gap(px(12.))
                .child(plural(s.files, "file"))
                .child(counts(Some(s.add), Some(s.del)))
                .when(count, |d| {
                    d.child(div().text_color(theme::mute()).child(format!("{} ahead, {} behind", s.ahead, s.behind)))
                })
                .into_any_element(),
        };
        Some(
            div()
                .flex_none()
                .h(px(34.))
                .px(theme::PAD)
                .flex()
                .items_center()
                .gap(px(10.))
                .border_t_1()
                .border_color(theme::line())
                .child(el().text_color(theme::bone()).child(one(base)))
                .child(div().flex_none().text_color(theme::mute()).child("─▸"))
                .child(el().text_color(theme::bone()).child(one(compare)))
                .child(div().flex_1())
                .child(end)
                .into_any_element(),
        )
    }

    // ───────────────────────────── commands ─────────────────────────────

    pub fn open_command(&mut self, cx: &mut Context<Self>) {
        self.close_overlays();
        self.command_query.clear();
        self.command_sel = 0;
        self.sheet_scroll = Default::default();
        self.input = Input::Command;
        cx.notify();
    }

    /// Commands, then files, then commits that match what is typed; best match first.
    pub fn command_items(&self) -> Vec<(Cmd, SheetRow)> {
        let q = self.command_query.trim();
        let (in_repo, comparing) = (self.repo_path.is_some(), self.in_compare());
        let mut out: Vec<(i64, Cmd, SheetRow)> = Vec::new();
        for (i, (name, key, place, _)) in COMMANDS.iter().enumerate() {
            let works = match place {
                Where::Any => true,
                Where::Review => in_repo && !comparing,
                // Without a repository there is no review to go back to.
                Where::Compare => comparing && (in_repo || *key != "Esc"),
            };
            if !works {
                continue;
            }
            let Some((score, hits)) = fuzzy(q, name) else { continue };
            let row = SheetRow {
                group: if q.is_empty() { "commands" } else { "" },
                main: name.to_string(),
                hits,
                note: String::new(),
                end: widgets::keys(key),
                faded: false,
            };
            // A command and a file that match alike: the command first.
            out.push((score + 40, Cmd::Run(i), row));
        }
        if let Some((_, changes)) = self.view_changes() {
            for c in changes.iter() {
                let Some((score, hits)) = fuzzy(q, &c.path) else { continue };
                let row = SheetRow {
                    group: if q.is_empty() { "files" } else { "" },
                    main: c.path.clone(),
                    hits,
                    note: String::new(),
                    end: "file".into(),
                    faded: self.view_commit.is_none() && self.is_read(&c.path),
                };
                out.push((score, Cmd::File(c.path.clone()), row));
            }
        }
        for (i, r) in self.commit_rows.iter().enumerate() {
            let super::app::CommitRow::Commit { group, idx } = r else { continue };
            let Some(c) = self.commit(*group, *idx) else { continue };
            let Some((score, hits)) = fuzzy(q, &commit_label(c)) else { continue };
            let row = SheetRow {
                group: if q.is_empty() { "commits" } else { "" },
                main: commit_label(c),
                hits,
                note: String::new(),
                end: "commit".into(),
                faded: false,
            };
            out.push((score - 20, Cmd::Commit(i), row));
        }
        if !q.is_empty() {
            out.sort_by_key(|x| std::cmp::Reverse(x.0));
        }
        out.into_iter().take(MAX_SHOWN).map(|(_, c, r)| (c, r)).collect()
    }

    pub fn run_command_at(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some((cmd, _)) = self.command_items().into_iter().nth(n) else { return };
        self.close_overlays();
        match cmd {
            Cmd::Run(i) => window.dispatch_action((COMMANDS[i].3)(), cx),
            Cmd::File(p) => self.open_path(&p, cx),
            Cmd::Commit(i) => {
                self.pane = super::app::Pane::Commits;
                self.select_commit_row(i, cx);
            }
        }
        cx.notify();
    }

    pub fn render_command(&self, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.command_items().into_iter().map(|(_, r)| r).collect();
        self.sheet(
            "command, file or commit",
            rows,
            self.command_sel,
            &self.command_query,
            "type a few letters",
            "Nothing matches",
            None,
            |this, n, window, cx| this.run_command_at(n, window, cx),
            cx,
        )
    }

    // ───────────────────────────── repositories ─────────────────────────────

    pub fn render_repo_menu(&self, cx: &mut Context<Self>) -> AnyElement {
        use super::welcome::RepoItem;
        let grouped = self.repo_query.is_empty();
        let rows = self
            .repo_menu_items()
            .into_iter()
            .map(|item| {
                let row = |main: String, note: String, end: String, faded: bool, group: &'static str| SheetRow {
                    group: if grouped { group } else { "" },
                    main,
                    hits: Vec::new(),
                    note,
                    end,
                    faded,
                };
                match item {
                    RepoItem::Recent(p) => {
                        let here = self.repo_path.as_ref() == Some(&p);
                        let gone = !p.exists();
                        let end = if here {
                            "open now"
                        } else if gone {
                            "not found"
                        } else {
                            ""
                        };
                        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        let folder = p.parent().map(|x| x.display().to_string()).unwrap_or_default();
                        row(name, super::scratch::tilde(&folder), end.into(), gone, "opened before")
                    }
                    RepoItem::Browse => row("open a folder…".into(), String::new(), widgets::keys("⌘O"), false, "more"),
                    RepoItem::Close => row("close this repository".into(), String::new(), String::new(), false, "more"),
                }
            })
            .collect();
        self.sheet(
            "repository",
            rows,
            self.repo_sel,
            &self.repo_query,
            "part of a name or folder",
            "No repository with that name",
            None,
            |this, n, _, cx| {
                if let Some(item) = this.repo_menu_items().get(n).cloned() {
                    this.activate_repo_item(item, cx);
                }
            },
            cx,
        )
    }
}

pub enum Cmd {
    Run(usize),
    File(String),
    Commit(usize),
}

/// Where a command does something.
#[derive(Clone, Copy, PartialEq)]
enum Where {
    Any,
    Review,
    Compare,
}

type Command = (&'static str, &'static str, Where, fn() -> Box<dyn gpui::Action>);

/// (name, key, where it works, action)
const COMMANDS: &[Command] = &[
    ("choose the old file", "b", Where::Compare, || Box::new(PickBase)),
    ("choose the new file", "c", Where::Compare, || Box::new(PickCompare)),
    ("swap the two sides", "S", Where::Compare, || Box::new(Swap)),
    ("read the files again", "r", Where::Compare, || Box::new(Refresh)),
    ("type in the old side", "1", Where::Compare, || Box::new(TypeOld)),
    ("type in the new side", "2", Where::Compare, || Box::new(TypeNew)),
    ("find in both sides", "/", Where::Compare, || Box::new(OpenFind)),
    ("only changes, or all lines", "e", Where::Compare, || Box::new(AllLines)),
    ("wrap long lines", "z", Where::Compare, || Box::new(ToggleWrap)),
    ("hide white space changes", "w", Where::Compare, || Box::new(ToggleWhitespace)),
    ("back to the review", "Esc", Where::Compare, || Box::new(Cancel)),
    ("start page", "q", Where::Compare, || Box::new(StartPage)),
    ("mark reviewed, go on", "x", Where::Review, || Box::new(MarkRead)),
    ("next file to read", "X", Where::Review, || Box::new(NextUnread)),
    ("undo the last mark", "u", Where::Review, || Box::new(UndoRead)),
    ("only what is new since I read it", "v", Where::Review, || Box::new(OnlyNew)),
    ("what is not committed yet, and back", "U", Where::Review, || Box::new(ToggleWork)),
    ("choose base", "⌘1", Where::Review, || Box::new(PickBase)),
    ("choose compare", "⌘2", Where::Review, || Box::new(PickCompare)),
    ("swap base and compare", "S", Where::Review, || Box::new(Swap)),
    ("what counts as a change, or as staged", "m", Where::Review, || Box::new(ToggleMode)),
    ("read the branches again", "⌘R", Where::Review, || Box::new(Refresh)),
    ("focus, only the code", "F", Where::Review, || Box::new(ToggleFocus)),
    ("find in the changes", "/", Where::Review, || Box::new(OpenFind)),
    ("filter files", "f", Where::Review, || Box::new(FocusFilter)),
    ("show all lines of this file", "e", Where::Review, || Box::new(AllLines)),
    ("old and new side by side", "s", Where::Review, || Box::new(ToggleSplit)),
    ("wrap long lines", "z", Where::Review, || Box::new(ToggleWrap)),
    ("hide white space changes", "w", Where::Review, || Box::new(ToggleWhitespace)),
    ("show or hide the side panel", "\\", Where::Review, || Box::new(ToggleSidebar)),
    ("show or hide reviewed files", "H", Where::Review, || Box::new(ToggleReviewed)),
    ("show or hide the map of changes", "", Where::Review, || Box::new(ToggleMap)),
    ("show or hide line numbers", "", Where::Review, || Box::new(ToggleNumbers)),
    ("show or hide the keys at the bottom", "", Where::Any, || Box::new(ToggleKeys)),
    ("files in folders or as a list", ".", Where::Review, || Box::new(ToggleTree)),
    ("commit order", "o", Where::Review, || Box::new(ToggleOrder)),
    ("copy path or hash", "y", Where::Review, || Box::new(CopyItem)),
    ("view: parts and colours", ",", Where::Any, || Box::new(OpenView)),
    ("compare two texts", "t", Where::Any, || Box::new(NewDiff)),
    ("compare two files", "⌥⌘N", Where::Any, || Box::new(CompareFiles)),
    ("another repository", "⌘P", Where::Any, || Box::new(SwitchRepo)),
    ("open a repository folder", "⌘O", Where::Any, || Box::new(OpenRepo)),
    ("new window", "⌘⇧N", Where::Any, || Box::new(NewWindow)),
    ("start page", "q", Where::Review, || Box::new(StartPage)),
    ("colours: amber", "", Where::Any, || Box::new(ThemeAmber)),
    ("colours: kerf", "", Where::Any, || Box::new(ThemeKerf)),
    ("colours: phosphor", "", Where::Any, || Box::new(ThemePhosphor)),
    ("colours: ice", "", Where::Any, || Box::new(ThemeIce)),
    ("what counts as a change", "F1", Where::Review, || Box::new(ShowInfo)),
    ("all keys", "?", Where::Any, || Box::new(ShowShortcuts)),
];
