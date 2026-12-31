<p align="center"><img src="assets/icon/kerf-256.png" width="96" alt=""></p>

<h1 align="center">Kerf</h1>

<p align="center"><b>Read what changed.</b><br>
A small, fast desktop app for reading diffs. Built in Rust for Windows, macOS and Linux.</p>

<p align="center">
  <a href="https://noorshikalgar.github.io/kerf/"><b>Try it in your browser</b></a> ·
  <a href="https://github.com/noorshikalgar/kerf/releases/latest"><b>Download</b></a> ·
  <a href="#keys">Keys</a> ·
  <a href="#build-it-yourself">Build it yourself</a>
</p>

<p align="center"><img src="docs/kerf.gif" width="900" alt="Kerf: pick a project, see the files that changed, read the red and green lines, mark files as read, search, and compare two pasted texts"></p>

Your editor writes the code and git keeps it. Kerf shows you what is different. That is the whole job: it never commits, pushes or changes a file in your project.

## What you can compare

| | |
|---|---|
| **Two branches** | also tags, remote branches, and any commit by its number, its message or `HEAD~3` |
| **Work you have not committed** | press `U`. Staged and not staged, in this folder or in any other worktree of the project |
| **Two files** | `kerf old.txt new.txt`, or drop them on the window. No git needed |
| **Two texts** | copy the old one, `Ctrl+V`, copy the new one, `Ctrl+V` |

## What makes reading easier

- **Your place is kept.** Mark a file as read with `x`. If it changes later, Kerf asks for it again, and `v` shows only what is new.
- **It follows your work.** Save, commit or switch a branch, and the screen is up to date by itself.
- **Only the code.** `F` hides everything else. Every other part of the window can be hidden too, with `,`.
- **Find in every changed file** with `/`, and reach any command or file with `:`.
- **One column or two**, changed words marked inside the line, syntax colours, long lines wrapped if you like, and a map of all changes at the edge.
- **Large projects.** 5,000 changed files open in about 2.5 seconds, and a file with 100,000 lines is compared in about 150 milliseconds (measured on our own computers).
- **Eight themes**, dark and light.

## Install

Take the file for your system from the [latest release](https://github.com/noorshikalgar/kerf/releases/latest). Kerf is not signed yet, so Windows and macOS may warn you the first time.

**Windows** (64-bit)
1. Unzip `Kerf-…-windows-x86_64.zip` and start `kerf.exe`.
2. If Windows shows a blue warning, choose **More info**, then **Run anyway**.

**macOS** (Apple Silicon and Intel)
1. Unzip `Kerf-…-macos-universal.zip` and move **Kerf.app** to Applications.
2. The first time, right-click it and choose **Open**. If macOS still refuses:
   ```bash
   xattr -dr com.apple.quarantine /Applications/Kerf.app
   ```
3. To start it from a terminal as `kerf`:
   ```bash
   ln -sf /Applications/Kerf.app/Contents/MacOS/kerf /usr/local/bin/kerf
   ```

**Linux** (x86_64), installs into `~/.local`:
```bash
tar xzf Kerf-*-linux-x86_64.tar.gz && ./Kerf-*/install.sh
```

The new look of 0.3 was tried by hand on Windows. On macOS and Linux only the automatic tests ran, so please [tell us](https://github.com/noorshikalgar/kerf/issues) if something looks wrong there.

## Start it

```bash
kerf .                  # this project
kerf old.txt new.txt    # two files
kerf                    # the start page, with what you read last
```

## Keys

Everything also works with the mouse. Press `?` in Kerf for the full list.

| Read | | Compare | |
|---|---|---|---|
| `n` `p` | next, previous change | `b` `c` | choose the old side, the new side |
| `]` `[` | next, previous file | `U` | work not committed yet, and back |
| `x` | mark as read, go on | `S` | swap the sides |
| `X` | next file to read | `m` | what counts as a change |
| `u` | undo the last mark | `t` `d` | two texts, two files |
| `v` | only what is new | | |

| Look | | Go | |
|---|---|---|---|
| `F` | only the code | `/` | find in the changes |
| `s` | one column or two | `f` | filter the files |
| `z` | wrap long lines | `:` | any command or file |
| `e` | all lines of the file | `Ctrl+P` | another project |
| `,` | parts and colours | `q` | start page |

On macOS use `⌘` where this page says `Ctrl`.

## What Kerf does not do

It is not a git client and not a merge tool: no commits, no pull requests, no solving of conflicts. It can not compare two folders yet.

## Build it yourself

You need Rust 1.88 or newer. On macOS 12 or newer, Xcode's Metal tools are not needed. On Linux, install these first:

```bash
sudo apt install gcc g++ pkg-config libasound2-dev libfontconfig-dev libwayland-dev libx11-xcb-dev libxkbcommon-x11-dev libvulkan-dev libzstd-dev libssl-dev
```

```bash
cargo run --release -- path/to/project
```

Tests, and the speed measurements:

```bash
cargo test
cargo test --release --test perf -- --ignored --nocapture
```

`scripts/` makes the same packages as a release. How the code is built up is in [docs/04-architecture.md](docs/04-architecture.md), how to work on it in [docs/05-workflow.md](docs/05-workflow.md). The page is in [`site/`](site/), plain HTML with no build step.

Kerf draws its window with [GPUI](https://www.gpui.rs/), the library made for the Zed editor. The icons are from [Lucide](https://lucide.dev).

## The name

A kerf is the thin cut a saw leaves behind. The icon is that: two sides, a little apart, with the cut between them.

## License

[MIT](LICENSE)
