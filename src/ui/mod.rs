//! GPUI front-end. One window, one root view (`Kerf`).

mod app;
mod args;
mod compare;
mod diff_view;
mod editor;
mod find;
mod frame;
mod icons;
mod info;
mod message;
mod one_line;
mod review;
mod scratch;
mod scrollbar;
mod sheet;
mod shortcuts;
mod sidebar;
mod state;
mod view_list;
mod welcome;
mod widgets;
mod work;

pub use app::Kerf;
pub use args::launch;
pub use icons::Assets;

/// What the app opens on start.
pub enum Launch {
    /// Last repository, if any.
    Default,
    /// Start page (new windows).
    Empty,
    Repo(PathBuf),
    /// `kerf a.txt b.txt` — plain diff of two files.
    Files(PathBuf, PathBuf),
    /// One file, or two of which one is not there.
    Named([Option<PathBuf>; 2], Option<scratch::Missing>),
    /// Start page, with something to say.
    Say(String),
}

use gpui::{
    actions, point, px, size, App, AppContext as _, Bounds, KeyBinding, Menu, MenuItem, SystemMenuType,
    TitlebarOptions, WindowBackgroundAppearance, WindowBounds, WindowOptions,
};
use std::path::PathBuf;

actions!(
    kerf,
    [
        OpenRepo,
        SwitchRepo,
        Refresh,
        PickBase,
        PickCompare,
        Swap,
        ToggleMode,
        ToggleWork,
        FilesTab,
        CommitsTab,
        BoxFiles,
        BoxCommits,
        BoxDiff,
        ToggleSidebar,
        ToggleFocus,
        ToggleReviewed,
        ToggleMessage,
        MessageDown,
        ToggleMap,
        ToggleNumbers,
        ToggleKeys,
        ToggleOrder,
        OpenView,
        OpenCommand,
        OpenFind,
        OtherSide,
        ConfirmBack,
        MarkRead,
        NextUnread,
        UndoRead,
        OnlyNew,
        AllLines,
        StartPage,
        Quit,
        Up,
        Down,
        Left,
        Right,
        Confirm,
        Cancel,
        NextFile,
        PrevFile,
        NextHunk,
        PrevHunk,
        ToggleSplit,
        ToggleWhitespace,
        ToggleWrap,
        ToggleTree,
        CopyItem,
        SetBase,
        SetCompare,
        TypeOld,
        TypeNew,
        CloseTab,
        NextTab,
        PrevTab,
        ShowInfo,
        NewDiff,
        CompareFiles,
        Paste,
        ShowShortcuts,
        NewWindow,
        ThemeAmber,
        ThemeKerf,
        ThemePhosphor,
        ThemeIce,
        ThemeBlackMetal,
        ThemeGruvboxDark,
        ThemeGruvboxLight,
        ThemeEverforestLight,
        CloseWindow,
        FocusFilter,
        PageUp,
        PageDown,
        Top,
        Bottom,
    ]
);

/// App-wide bindings are scoped to the root view's contexts. A binding with *no* context
/// matches at the deepest level in gpui and would override the editor's Enter / arrows / ⌘V;
/// scoped, the editor's (deeper) `KerfEditor` bindings win while it has focus.
const ROOT: &str = "Kerf || KerfInput || KerfStart || KerfCompare";
/// Single-key app shortcuts (j k n p s w …): only while no text input is active *and* no
/// editor is in the focus path (`!` checks the whole context stack, so this holds even on
/// the first frame after focus moves into an editor).
const LETTERS: &str = "Kerf && !KerfEditor";
/// The start page has its own few letters.
const START: &str = "KerfStart && !KerfEditor";
/// Two files or texts, while no text has the keyboard. The keys of the review are not there.
const COMPARE: &str = "KerfCompare && !KerfEditor";
/// Typing in one of our own fields (filter, find, a list), not in a text editor.
const FIELD: &str = "KerfInput && !KerfEditor";

/// All app-level key bindings.
fn app_bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("secondary-o", OpenRepo, Some(ROOT)),
        KeyBinding::new("secondary-r", Refresh, Some(ROOT)),
        KeyBinding::new("secondary-1", PickBase, Some(ROOT)),
        KeyBinding::new("secondary-2", PickCompare, Some(ROOT)),
        KeyBinding::new("secondary-shift-s", Swap, Some(ROOT)),
        KeyBinding::new("secondary-shift-m", ToggleMode, Some(ROOT)),
        KeyBinding::new("secondary-shift-f", FilesTab, Some(ROOT)),
        KeyBinding::new("secondary-shift-c", CommitsTab, Some(ROOT)),
        KeyBinding::new("secondary-b", ToggleSidebar, Some(ROOT)),
        KeyBinding::new("secondary-q", Quit, Some(ROOT)),
        KeyBinding::new("secondary-w", CloseTab, Some(ROOT)),
        KeyBinding::new("secondary-shift-]", NextTab, Some(ROOT)),
        KeyBinding::new("secondary-shift-[", PrevTab, Some(ROOT)),
        KeyBinding::new("ctrl-tab", NextTab, Some(ROOT)),
        KeyBinding::new("ctrl-shift-tab", PrevTab, Some(ROOT)),
        KeyBinding::new("secondary-p", SwitchRepo, Some(ROOT)),
        KeyBinding::new("f1", ShowInfo, Some(ROOT)),
        KeyBinding::new("secondary-n", NewDiff, Some(ROOT)),
        KeyBinding::new("alt-secondary-n", CompareFiles, Some(ROOT)),
        KeyBinding::new("secondary-shift-n", NewWindow, Some(ROOT)),
        KeyBinding::new("secondary-shift-w", CloseWindow, Some(ROOT)),
        KeyBinding::new("secondary-v", Paste, Some(ROOT)),
        KeyBinding::new("secondary-/", ShowShortcuts, Some(ROOT)),
        KeyBinding::new("secondary-f", OpenFind, Some(ROOT)),
        // Navigation works in both normal and text-input mode.
        KeyBinding::new("up", Up, Some(ROOT)),
        KeyBinding::new("down", Down, Some(ROOT)),
        KeyBinding::new("enter", Confirm, Some(ROOT)),
        KeyBinding::new("escape", Cancel, Some(ROOT)),
        // Single-letter keys only when no text input is active.
        KeyBinding::new("k", Up, Some(LETTERS)),
        KeyBinding::new("j", Down, Some(LETTERS)),
        KeyBinding::new("left", Left, Some(LETTERS)),
        KeyBinding::new("right", Right, Some(LETTERS)),
        KeyBinding::new("h", Left, Some(LETTERS)),
        KeyBinding::new("l", Right, Some(LETTERS)),
        KeyBinding::new("]", NextFile, Some(LETTERS)),
        KeyBinding::new("[", PrevFile, Some(LETTERS)),
        KeyBinding::new("n", NextHunk, Some(LETTERS)),
        KeyBinding::new("p", PrevHunk, Some(LETTERS)),
        KeyBinding::new("s", ToggleSplit, Some(LETTERS)),
        KeyBinding::new("w", ToggleWhitespace, Some(LETTERS)),
        KeyBinding::new("z", ToggleWrap, Some(LETTERS)),
        KeyBinding::new("y", CopyItem, Some(LETTERS)),
        KeyBinding::new("b", SetBase, Some(LETTERS)),
        KeyBinding::new("c", SetCompare, Some(LETTERS)),
        KeyBinding::new("x", MarkRead, Some(LETTERS)),
        KeyBinding::new("shift-x", NextUnread, Some(LETTERS)),
        KeyBinding::new("u", UndoRead, Some(LETTERS)),
        KeyBinding::new("v", OnlyNew, Some(LETTERS)),
        KeyBinding::new("e", AllLines, Some(LETTERS)),
        KeyBinding::new("m", ToggleMode, Some(LETTERS)),
        KeyBinding::new("shift-u", ToggleWork, Some(LETTERS)),
        KeyBinding::new("shift-s", Swap, Some(LETTERS)),
        KeyBinding::new("o", ToggleOrder, Some(LETTERS)),
        KeyBinding::new("1", BoxFiles, Some(LETTERS)),
        KeyBinding::new("2", BoxCommits, Some(LETTERS)),
        KeyBinding::new("3", BoxDiff, Some(LETTERS)),
        KeyBinding::new("shift-f", ToggleFocus, Some(LETTERS)),
        KeyBinding::new("shift-h", ToggleReviewed, Some(LETTERS)),
        KeyBinding::new("i", ToggleMessage, Some(LETTERS)),
        KeyBinding::new("shift-i", MessageDown, Some(LETTERS)),
        KeyBinding::new("\\", ToggleSidebar, Some(LETTERS)),
        KeyBinding::new(".", ToggleTree, Some(LETTERS)),
        KeyBinding::new(",", OpenView, Some(LETTERS)),
        KeyBinding::new("t", NewDiff, Some(LETTERS)),
        KeyBinding::new("q", StartPage, Some(LETTERS)),
        KeyBinding::new("f", FocusFilter, Some(LETTERS)),
        KeyBinding::new("/", OpenFind, Some(LETTERS)),
        // Some keyboards report the character, others the key with Shift.
        KeyBinding::new(":", OpenCommand, Some(LETTERS)),
        KeyBinding::new("shift-;", OpenCommand, Some(LETTERS)),
        KeyBinding::new("?", ShowShortcuts, Some(LETTERS)),
        KeyBinding::new("shift-/", ShowShortcuts, Some(LETTERS)),
        KeyBinding::new("o", OpenRepo, Some(START)),
        KeyBinding::new("t", NewDiff, Some(START)),
        KeyBinding::new("d", CompareFiles, Some(START)),
        KeyBinding::new("q", StartPage, Some(START)),
        KeyBinding::new("j", Down, Some(START)),
        KeyBinding::new("k", Up, Some(START)),
        KeyBinding::new("left", Left, Some(START)),
        KeyBinding::new("right", Right, Some(START)),
        KeyBinding::new(",", OpenView, Some(START)),
        KeyBinding::new(":", OpenCommand, Some(START)),
        KeyBinding::new("shift-;", OpenCommand, Some(START)),
        KeyBinding::new("?", ShowShortcuts, Some(START)),
        KeyBinding::new("shift-/", ShowShortcuts, Some(START)),
        KeyBinding::new("u", UndoRead, Some(START)),
        KeyBinding::new("n", NextHunk, Some(COMPARE)),
        KeyBinding::new("p", PrevHunk, Some(COMPARE)),
        KeyBinding::new("b", SetBase, Some(COMPARE)),
        KeyBinding::new("c", SetCompare, Some(COMPARE)),
        KeyBinding::new("shift-s", Swap, Some(COMPARE)),
        KeyBinding::new("w", ToggleWhitespace, Some(COMPARE)),
        KeyBinding::new("z", ToggleWrap, Some(COMPARE)),
        KeyBinding::new("e", AllLines, Some(COMPARE)),
        KeyBinding::new("/", OpenFind, Some(COMPARE)),
        KeyBinding::new("shift-enter", ConfirmBack, Some(COMPARE)),
        KeyBinding::new("r", Refresh, Some(COMPARE)),
        KeyBinding::new("1", TypeOld, Some(COMPARE)),
        KeyBinding::new("2", TypeNew, Some(COMPARE)),
        KeyBinding::new("t", NewDiff, Some(COMPARE)),
        KeyBinding::new("d", CompareFiles, Some(COMPARE)),
        KeyBinding::new("]", NextTab, Some(COMPARE)),
        KeyBinding::new("[", PrevTab, Some(COMPARE)),
        KeyBinding::new("k", Up, Some(COMPARE)),
        KeyBinding::new("j", Down, Some(COMPARE)),
        KeyBinding::new("pageup", PageUp, Some(COMPARE)),
        KeyBinding::new("pagedown", PageDown, Some(COMPARE)),
        KeyBinding::new("space", PageDown, Some(COMPARE)),
        KeyBinding::new("shift-space", PageUp, Some(COMPARE)),
        KeyBinding::new("g", Top, Some(COMPARE)),
        KeyBinding::new("shift-g", Bottom, Some(COMPARE)),
        KeyBinding::new("q", StartPage, Some(COMPARE)),
        KeyBinding::new(",", OpenView, Some(COMPARE)),
        KeyBinding::new(":", OpenCommand, Some(COMPARE)),
        KeyBinding::new("shift-;", OpenCommand, Some(COMPARE)),
        KeyBinding::new("?", ShowShortcuts, Some(COMPARE)),
        KeyBinding::new("shift-/", ShowShortcuts, Some(COMPARE)),
        KeyBinding::new("shift-enter", ConfirmBack, Some(FIELD)),
        KeyBinding::new("shift-enter", ConfirmBack, Some(LETTERS)),
        KeyBinding::new("tab", OtherSide, Some(FIELD)),
        KeyBinding::new("pageup", PageUp, Some(LETTERS)),
        KeyBinding::new("pagedown", PageDown, Some(LETTERS)),
        KeyBinding::new("space", PageDown, Some(LETTERS)),
        KeyBinding::new("shift-space", PageUp, Some(LETTERS)),
        KeyBinding::new("g", Top, Some(LETTERS)),
        KeyBinding::new("shift-g", Bottom, Some(LETTERS)),
    ]
}

pub fn init(cx: &mut App) {
    // Apply the saved theme before any window renders.
    if let Some(t) = state::Persisted::load().theme.as_deref().and_then(crate::theme::ThemeId::from_key) {
        crate::theme::set_current(t);
    }
    editor::init(cx);
    cx.bind_keys(app_bindings());
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &NewWindow, cx| open_window(cx, Launch::Empty));
    // Quit when the last window closes.
    cx.on_window_closed(|cx| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    set_menus(cx);
}

fn set_menus(cx: &mut App) {
    cx.set_menus(vec![
        Menu {
            name: "Kerf".into(),
            items: vec![
                MenuItem::action("Keyboard Shortcuts", ShowShortcuts),
                MenuItem::separator(),
                MenuItem::os_submenu("Services", SystemMenuType::Services),
                MenuItem::separator(),
                MenuItem::action("Quit Kerf", Quit),
            ],
        },
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Window", NewWindow),
                MenuItem::action("New Diff", NewDiff),
                MenuItem::action("Compare Files…", CompareFiles),
                MenuItem::separator(),
                MenuItem::action("Open Repository…", OpenRepo),
                MenuItem::action("Refresh", Refresh),
                MenuItem::separator(),
                MenuItem::action("Close Tab", CloseTab),
                MenuItem::action("Close Window", CloseWindow),
            ],
        },
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Focus", ToggleFocus),
                MenuItem::action("Parts and Colours…", OpenView),
                MenuItem::action("Side Panel", ToggleSidebar),
                MenuItem::action("Split / Unified", ToggleSplit),
                MenuItem::action("Wrap Lines", ToggleWrap),
                MenuItem::action("Ignore Whitespace", ToggleWhitespace),
                MenuItem::separator(),
                MenuItem::action("Theme: Amber", ThemeAmber),
                MenuItem::action("Theme: Kerf", ThemeKerf),
                MenuItem::action("Theme: Phosphor", ThemePhosphor),
                MenuItem::action("Theme: Ice", ThemeIce),
                MenuItem::action("Theme: Black Metal", ThemeBlackMetal),
                MenuItem::action("Theme: Gruvbox Dark", ThemeGruvboxDark),
                MenuItem::action("Theme: Gruvbox Light", ThemeGruvboxLight),
                MenuItem::action("Theme: Everforest Light", ThemeEverforestLight),
                MenuItem::separator(),
                MenuItem::action("Not Committed Yet", ToggleWork),
                MenuItem::action("Since They Split / Tip to Tip", ToggleMode),
                MenuItem::action("What Counts as a Change", ShowInfo),
            ],
        },
    ]);
}

pub fn open_window(cx: &mut App, launch: Launch) {
    // Cascade new windows so they don't stack exactly on top of each other.
    let n = cx.windows().len() as f32;
    let mut bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
    bounds.origin.x += px(28. * n);
    bounds.origin.y += px(28. * n);
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            // macOS: our own titlebar under transparent chrome, traffic lights inset.
            // Linux: ask for server decorations; where the compositor refuses (e.g. GNOME
            // Wayland) the titlebar draws its own window controls. Windows: our top row is the title bar;
            // Windows still moves, snaps and resizes the window.
            titlebar: Some(TitlebarOptions {
                title: Some("Kerf".into()),
                appears_transparent: cfg!(any(target_os = "macos", windows)),
                traffic_light_position: cfg!(target_os = "macos").then(|| point(px(12.), px(10.))),
            }),
            window_decorations: Some(gpui::WindowDecorations::Server),
            window_background: WindowBackgroundAppearance::Opaque,
            window_min_size: Some(size(px(900.), px(600.))),
            ..Default::default()
        },
        |window, cx| cx.new(|cx| Kerf::new(launch, window, cx)),
    )
    .expect("open window");
    cx.activate(true);
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{KeyContext, Keymap, Keystroke};

    fn resolve(key: &str, contexts: &[&str]) -> String {
        let mut bindings = editor::bindings();
        bindings.extend(app_bindings());
        let keymap = Keymap::new(bindings);
        let stack: Vec<KeyContext> = contexts.iter().map(|c| KeyContext::parse(c).unwrap()).collect();
        let (found, _) = keymap.bindings_for_input(&[Keystroke::parse(key).unwrap()], &stack);
        found.first().map(|b| b.action().name().to_string()).unwrap_or_default()
    }

    #[test]
    fn editor_keys_beat_app_keys_while_editing() {
        let editing = ["KerfInput", "KerfEditor"];
        assert_eq!(resolve("enter", &editing), "kerf_editor::Newline");
        assert_eq!(resolve("up", &editing), "kerf_editor::Up");
        assert_eq!(resolve("secondary-v", &editing), "kerf_editor::Paste");
        assert_eq!(resolve("escape", &editing), "kerf_editor::Blur");
        assert_eq!(resolve("secondary-shift-backspace", &editing), "kerf_editor::ClearAll");
        assert_eq!(resolve("alt-down", &editing), "kerf_editor::MoveLineDown");
        // App shortcuts without an editor binding still work while typing.
        assert_eq!(resolve("secondary-w", &editing), "kerf::CloseTab");
        assert_eq!(resolve("secondary-shift-n", &editing), "kerf::NewWindow");
        assert_eq!(resolve("alt-secondary-n", &["Kerf"]), "kerf::CompareFiles");
    }

    /// Linux / Windows editing conventions (runs on those CI runners).
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn pc_editor_keys_follow_platform_conventions() {
        let editing = ["KerfInput", "KerfEditor"];
        assert_eq!(resolve("ctrl-left", &editing), "kerf_editor::WordLeft");
        assert_eq!(resolve("ctrl-backspace", &editing), "kerf_editor::BackspaceWord");
        assert_eq!(resolve("ctrl-home", &editing), "kerf_editor::DocStart");
        assert_eq!(resolve("ctrl-y", &editing), "kerf_editor::Redo");
        assert_eq!(resolve("ctrl-v", &editing), "kerf_editor::Paste");
        assert_eq!(resolve("ctrl-o", &["Kerf"]), "kerf::OpenRepo");
    }

    #[test]
    fn app_keys_work_outside_the_editor() {
        assert_eq!(resolve("enter", &["Kerf"]), "kerf::Confirm");
        assert_eq!(resolve("j", &["Kerf"]), "kerf::Down");
        // Single-letter app keys are off while a text input is active.
        assert_eq!(resolve("j", &["KerfInput"]), "");
        // Even if the root still says "Kerf" (focus just moved), an editor in the stack wins.
        assert_eq!(resolve("h", &["Kerf", "KerfEditor"]), "");
        // Two files or texts have their own keys, and none of the review's.
        assert_eq!(resolve("n", &["KerfCompare"]), "kerf::NextHunk");
        assert_eq!(resolve("r", &["KerfCompare"]), "kerf::Refresh");
        assert_eq!(resolve("x", &["KerfCompare"]), "");
        assert_eq!(resolve("n", &["KerfCompare", "KerfEditor"]), "");
    }
}

#[cfg(test)]
mod tests_ui;
