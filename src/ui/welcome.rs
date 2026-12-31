//! Start page: what to open, and everything to go on with, latest first. Also the repository list.

use super::app::Kerf;
use super::compare::{file_name, folder};
use super::icons::{app_icon, icon, progress_on_fill};
use super::one_line::one;
use super::scratch::tilde;
use super::widgets::{self, boxed, ch, el, link_on, on_top};
use super::*;
use crate::theme;
use gpui::{div, prelude::*, px, AnyElement, Context, Div, FontWeight, Stateful, Window};

const MAX_RECENTS: usize = 9;

/// What Enter does on each line of the start page.
#[derive(Debug, Clone, PartialEq)]
pub enum StartItem {
    Open,
    Texts,
    Files,
    Keys,
    Repo(PathBuf),
    /// Two files, open or not.
    Pair(PathBuf, PathBuf),
    /// A compare with typed text: only as long as Kerf runs.
    Text(u64),
}

/// What to do besides going on: always the last items, side by side.
const ACTIONS: [(StartItem, &str, &str); 4] = [
    (StartItem::Open, "o", "open repo"),
    (StartItem::Texts, "t", "two texts"),
    (StartItem::Files, "d", "two files"),
    (StartItem::Keys, "?", "all keys"),
];

impl Kerf {
    pub fn toggle_start(&mut self, cx: &mut Context<Self>) {
        if self.repo_path.is_some() || self.active_tab.is_some() {
            self.close_overlays();
            self.start_open = !self.start_open;
            self.start_sel = 0;
        }
        cx.notify();
    }

    /// Repositories, two files and typed texts in one list, the latest first.
    fn start_list(&self) -> Vec<StartItem> {
        let at = |p: &PathBuf| self.persisted.opened.get(&p.display().to_string()).copied().unwrap_or(0);
        let mut list: Vec<(u64, StartItem)> =
            self.persisted.recents.iter().map(|p| (at(p), StartItem::Repo(p.clone()))).collect();
        let pairs = &self.persisted.pairs;
        list.extend(pairs.iter().map(|p| (p.at, StartItem::Pair(p.left.clone(), p.right.clone()))));
        list.extend(self.editors.iter().filter_map(|(id, p)| {
            let listed =
                self.compare_files(*id).is_some_and(|(l, r)| pairs.iter().any(|x| x.left == l && x.right == r));
            (!listed && p.facts.empty != [true, true]).then_some((p.touched, StartItem::Text(*id)))
        }));
        list.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        list.into_iter().take(MAX_RECENTS).map(|(_, item)| item).collect()
    }

    pub fn start_items(&self) -> Vec<StartItem> {
        self.start_list().into_iter().chain(ACTIONS.into_iter().map(|(item, ..)| item)).collect()
    }

    /// How many lines the list has; the buttons come after them.
    pub fn start_len(&self) -> usize {
        self.start_list().len()
    }

    /// Up and down: through the list, then along the buttons. Up from any button is the list again.
    pub fn start_step(&mut self, down: bool) {
        let (list, all) = (self.start_len(), self.start_items().len());
        self.start_sel = match self.start_sel {
            at if down => (at + 1).min(all - 1),
            at if at >= list && list > 0 => list - 1,
            at => at.saturating_sub(1),
        };
    }

    /// Left and right: along the buttons.
    pub fn start_side(&mut self, right: bool, cx: &mut Context<Self>) {
        let (list, all) = (self.start_len(), self.start_items().len());
        if self.start_sel >= list {
            self.start_sel =
                if right { (self.start_sel + 1).min(all - 1) } else { self.start_sel.saturating_sub(1).max(list) };
            cx.notify();
        }
    }

    fn start_forget(&mut self, item: &StartItem, cx: &mut Context<Self>) {
        match item {
            StartItem::Repo(p) => self.persisted.recents.retain(|r| r != p),
            StartItem::Pair(l, r) => {
                self.persisted.forget_pair(l, r);
                // Still open with something typed into it: then `u` brings that back.
                if let Some(id) = self.compare_of(l, r) {
                    self.drop_text(id, cx);
                }
            }
            StartItem::Text(id) => self.drop_text(*id, cx),
            _ => {}
        }
        self.persisted.save();
        self.start_sel = 0;
        cx.notify();
    }

    pub fn start_pick(&mut self, n: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.start_items().get(n).cloned() {
            Some(StartItem::Open) => self.prompt_open(cx),
            Some(StartItem::Texts) => self.new_scratch(cx),
            Some(StartItem::Files) => self.prompt_compare_files(cx),
            Some(StartItem::Keys) => window.dispatch_action(Box::new(ShowShortcuts), cx),
            Some(StartItem::Repo(p)) => self.go_to_repo(p, cx),
            Some(StartItem::Text(id)) => self.show_compare(id, cx),
            Some(StartItem::Pair(l, r)) => {
                let gone = [&l, &r].into_iter().find(|p| !p.exists());
                match gone.filter(|_| self.compare_of(&l, &r).is_none()) {
                    Some(p) => self.flash(format!("{} is not there any more", tilde(&p.display().to_string())), cx),
                    None => self.open_files_diff(l, r, cx),
                }
            }
            None => {}
        }
    }

    /// Opens a repository from a list, or just returns to it when it is the open one.
    pub fn go_to_repo(&mut self, p: PathBuf, cx: &mut Context<Self>) {
        if self.repo_path.as_ref() == Some(&p) {
            self.start_open = false;
            if self.active_scratch().is_some() {
                self.back_to_review(cx);
            }
            cx.notify();
        } else if p.exists() {
            self.open_repo(p, cx);
        } else {
            self.flash(format!("{} is not there any more", tilde(&p.display().to_string())), cx);
        }
    }

    pub fn render_start_page(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        // Nine repositories still fit the smallest window.
        let small = f32::from(window.viewport_size().height) < 760.;
        let row_h = px(if small { 28. } else { 36. });
        let item = |n: usize, key: String, cx: &mut Context<Self>| -> Stateful<Div> {
            let on = n == self.start_sel;
            div()
                .id(("start", n))
                .px(theme::PAD)
                .flex()
                .items_center()
                .gap(px(12.))
                .whitespace_nowrap()
                .cursor_pointer()
                .text_color(if on { theme::on() } else { theme::bone() })
                .when(on, |d| d.bg(theme::frost()))
                .when(!on, |d| d.hover(|s| s.bg(theme::ash())))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.start_sel = n;
                    this.start_pick(n, window, cx)
                }))
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::BOLD)
                        .text_color(if on { theme::on() } else { theme::frost() })
                        .child(key),
                )
        };
        let items = self.start_items();
        let list = items.len() - ACTIONS.len();
        let in_list = self.start_sel < list;
        let recent = boxed(in_list)
            .w_full()
            .pt(px(14.))
            .pb(px(12.))
            .children(items.iter().take(list).enumerate().map(|(n, it)| {
                let StartItem::Repo(p) = it else {
                    return self.compare_line(n, it, item(n, (n + 1).to_string(), cx), row_h, cx);
                };
                let on = n == self.start_sel;
                let quiet = if on { theme::on() } else { theme::mute() };
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let key = p.display().to_string();
                let gone = !p.exists();
                let what = match self.persisted.ranges.get(&key) {
                    Some((b, c)) => pieces(vec![short(b).to_string(), short(c).to_string()]),
                    None => div().flex().child(el().child(one(tilde(&key)))),
                };
                let (tip, remove) = (tilde(&key), it.clone());
                let done = self.persisted.progress.get(&key).copied().filter(|(_, all)| *all > 0);
                item(n, (n + 1).to_string(), cx)
                    .h(row_h)
                    .group("recent")
                    .tooltip(move |_, cx| cx.new(|_| widgets::Tip(tip.clone().into())).into())
                    .child(icon("folder-git-2", if on { theme::on() } else { theme::frost() }))
                    .child(
                        el().flex_none()
                            .max_w(px(220.))
                            .font_weight(FontWeight::MEDIUM)
                            .when(gone, |d| d.text_color(quiet))
                            .child(one(name)),
                    )
                    .child(what.flex_1().min_w_0().text_color(quiet))
                    .when(gone, |d| d.child(div().flex_none().text_color(quiet).child("not found")))
                    .when_some(self.unsaved.get(p).copied().filter(|n| *n > 0 && !gone), |d, n| {
                        d.child(
                            div()
                                .flex_none()
                                .text_color(if on { theme::on() } else { theme::frost() })
                                .child(format!("{n} not committed")),
                        )
                    })
                    .child(forget_link(n, "Take it off this list. The repository stays as it is", on, gone).on_click(
                        cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.start_forget(&remove, cx);
                        }),
                    ))
                    .when_some(done.filter(|_| !gone), |d, (done, all)| {
                        let left = all.saturating_sub(done);
                        let text = if left == 0 { "all read".into() } else { format!("{left} to read") };
                        d.child(if on {
                            progress_on_fill(done, all, ch(10.))
                        } else {
                            widgets::progress(done, all, 10.)
                        })
                        .child(div().w(ch(12.)).flex_none().flex().justify_end().text_color(quiet).child(text))
                    })
                    .into_any_element()
            }))
            .child(on_top().text_color(if in_list { theme::frost() } else { theme::body() }).child("go on"));
        let actions =
            div().w_full().flex().gap(px(12.)).children(ACTIONS.into_iter().enumerate().map(|(i, (_, key, words))| {
                let on = list + i == self.start_sel;
                item(list + i, key.into(), cx)
                    .flex_1()
                    .h(px(if small { 40. } else { 44. }))
                    .border_1()
                    .border_color(if on { theme::frost() } else { theme::line() })
                    .child(words)
            }));
        let gap = px(if small { 24. } else { 44. });
        div()
            .id("start-page")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .px(px(16.))
            .py(px(12.))
            .child(
                // Auto margins centre it, and keep the top reachable when it is taller than the window.
                div()
                    .m_auto()
                    .flex_none()
                    .w_full()
                    .max_w(px(720.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(gap)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .child(app_icon(if small { 64. } else { 96. }))
                            .child(
                                div()
                                    .mt(px(if small { 8. } else { 16. }))
                                    .text_size(px(28.))
                                    .line_height(px(36.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(theme::bone())
                                    .child("Kerf"),
                            )
                            .child(div().mt(px(4.)).child("the cut between two branches, or any two texts")),
                    )
                    .when_some(self.repo_error.clone(), |d, e| {
                        d.child(
                            div()
                                .px(theme::PAD)
                                .py(px(8.))
                                .border_1()
                                .border_color(theme::del_fg())
                                .text_color(theme::del_fg())
                                .child(e),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap(px(20.))
                            .when(list > 0, |d| d.child(recent))
                            .child(actions),
                    ),
            )
            .into_any_element()
    }

    /// Two files or typed texts in the list.
    fn compare_line(
        &self,
        n: usize,
        it: &StartItem,
        line: Stateful<Div>,
        row_h: gpui::Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let on = n == self.start_sel;
        let quiet = if on { theme::on() } else { theme::mute() };
        let accent = if on { theme::on() } else { theme::frost() };
        let warn = if on { theme::on() } else { theme::mod_fg() };
        // (icon, what it is, where, how it ended, its colour, tooltip, tooltip of the cross)
        let (pic, main, what, end, end_color, tip, cross, gone) = match it {
            StartItem::Pair(l, r) => {
                let open = self.compare_of(l, r).and_then(|id| self.editors.get(&id));
                let gone = !l.exists() || !r.exists();
                let edited = open.is_some_and(|p| p.facts.edited != [false, false]);
                let (ln, rn, lf, rf) = (file_name(l), file_name(r), folder(l), folder(r));
                let main = if ln == rn { vec![ln] } else { vec![ln, rn] };
                let what = if lf == rf { vec![lf] } else { vec![lf, rf] };
                let changes =
                    self.persisted.pairs.iter().find(|p| p.left == *l && p.right == *r).and_then(|p| p.changes);
                let (end, color) = match (gone, edited, changes) {
                    (_, true, _) => ("edited here".into(), warn),
                    (true, ..) => ("not found".into(), quiet),
                    (_, _, Some(0)) => ("no difference".into(), quiet),
                    (_, _, Some(c)) => (widgets::plural(c, "change"), quiet),
                    _ => (String::new(), quiet),
                };
                let tip = format!("{} → {}", tilde(&l.display().to_string()), tilde(&r.display().to_string()));
                let cross = "Take it off this list. The files stay as they are";
                ("file-diff", main, what, end, color, tip, cross, gone && !edited)
            }
            StartItem::Text(id) => {
                let snippet = self.editors.get(id).map(|p| p.facts.snippet.clone()).unwrap_or_default();
                let tip = "Typed text is only in memory, never on disk. It is gone when you close Kerf";
                let what = if snippet.is_empty() { vec![] } else { vec![format!("\"{snippet}\"")] };
                let main = match self.compare_names(*id) {
                    [Some(l), Some(r)] if l != r => vec![l, r],
                    [Some(one), None] | [None, Some(one)] => vec![one],
                    _ => vec!["two texts".into()],
                };
                let end = "until you close Kerf".to_string();
                ("text", main, what, end, quiet, tip.into(), "Throw this text away", false)
            }
            _ => return div().into_any_element(),
        };
        let remove = it.clone();
        line.h(row_h)
            .group("recent")
            .tooltip(move |_, cx| cx.new(|_| widgets::Tip(tip.clone().into())).into())
            .child(icon(pic, accent))
            .child(
                pieces(main)
                    .flex_none()
                    .max_w(px(360.))
                    .font_weight(FontWeight::MEDIUM)
                    .when(gone, |d| d.text_color(quiet)),
            )
            .child(pieces(what).flex_1().min_w_0().text_color(quiet))
            .child(forget_link(n, cross, on, gone).on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.start_forget(&remove, cx);
            })))
            .child(div().flex_none().text_color(end_color).child(end))
            .into_any_element()
    }

    // ───────────────────────────── repository switcher ─────────────────────────────

    pub fn open_repo_menu(&mut self, cx: &mut Context<Self>) {
        self.close_overlays();
        self.repo_menu_open = true;
        self.sheet_scroll = Default::default();
        self.repo_query.clear();
        // Preselect the first repo that isn't the current one.
        self.repo_sel = self
            .repo_menu_items()
            .iter()
            .position(|i| matches!(i, RepoItem::Recent(p) if Some(p) != self.repo_path.as_ref()))
            .unwrap_or(0);
        self.input = super::app::Input::RepoMenu;
        cx.notify();
    }

    pub fn close_repo_menu(&mut self, cx: &mut Context<Self>) {
        self.repo_menu_open = false;
        if self.input == super::app::Input::RepoMenu {
            self.input = super::app::Input::None;
        }
        cx.notify();
    }

    /// Everything the switcher lists, in keyboard order: matching recents, then actions.
    pub fn repo_menu_items(&self) -> Vec<RepoItem> {
        let q = self.repo_query.to_lowercase();
        let mut items: Vec<RepoItem> = self
            .persisted
            .recents
            .iter()
            .filter(|p| q.is_empty() || p.display().to_string().to_lowercase().contains(&q))
            .take(MAX_RECENTS)
            .cloned()
            .map(RepoItem::Recent)
            .collect();
        items.push(RepoItem::Browse);
        if self.repo_path.is_some() && q.is_empty() {
            items.push(RepoItem::Close);
        }
        items
    }

    pub fn activate_repo_item(&mut self, item: RepoItem, cx: &mut Context<Self>) {
        self.close_repo_menu(cx);
        match item {
            RepoItem::Recent(p) if p.exists() && Some(&p) != self.repo_path.as_ref() => self.open_repo(p, cx),
            RepoItem::Recent(_) => {}
            RepoItem::Browse => self.prompt_open(cx),
            RepoItem::Close => self.close_repo(cx),
        }
    }

    /// Leaves git mode: back to the start page (plain-diff tabs stay open).
    pub fn close_repo(&mut self, cx: &mut Context<Self>) {
        self.repo_path = None;
        self.repo_name.clear();
        self.repo_error = None;
        self.refs = Default::default();
        self.commits = Default::default();
        self.base = None;
        self.compare = None;
        self.home = None;
        self.folders = Default::default();
        self.reading = false;
        self.range = super::app::RangeState::Idle;
        self.view_commit = None;
        self.focus_mode = false;
        self.find = Default::default();
        self.read.clear();
        self.rebuild_rows();
        self.persisted.last_repo = None;
        self.persisted.save();
        // Compares stay; the other tabs belong to the closed repository.
        let active_scratch = self.active_scratch().map(|s| s.id);
        self.tabs.retain(|t| t.target.scratch.is_some());
        self.active_tab = None;
        self.diff = super::app::DiffState::Empty;
        let idx = active_scratch
            .and_then(|id| self.tabs.iter().position(|t| t.target.scratch.as_ref().is_some_and(|s| s.id == id)));
        if let Some(i) = idx {
            self.activate_tab(i, cx);
        }
        cx.notify();
    }
}

/// A row in the repository switcher.
#[derive(Clone, Debug, PartialEq)]
pub enum RepoItem {
    Recent(PathBuf),
    Browse,
    Close,
}

/// One or two names with the arrow between them. A long one gives way, so the other stays visible.
fn pieces(names: Vec<String>) -> Div {
    let mut d = div().flex().gap(px(8.)).min_w_0().overflow_hidden();
    for (i, name) in names.into_iter().enumerate() {
        let mut part = el().child(one(name.clone()));
        part.style().flex_shrink = Some(if name.chars().count() > 12 { 1. } else { 0. });
        d = d.when(i > 0, |d| d.child(div().flex_none().child("─▸"))).child(part);
    }
    d
}

fn forget_link(n: usize, tip: &'static str, on: bool, always: bool) -> Stateful<Div> {
    link_on(("forget", n), "✕", tip, on)
        .px(px(6.))
        .text_color(if on { theme::on() } else { theme::mute() })
        .when(!always && !on, |d| d.invisible().group_hover("recent", |s| s.visible()))
}

/// Full commit hashes are for git; people read seven letters.
fn short(name: &str) -> &str {
    if name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit()) {
        &name[..7]
    } else {
        name
    }
}
