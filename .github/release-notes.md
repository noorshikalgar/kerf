Kerf has a new look, and it can now show work you have not committed.

**[Try it in your browser](https://noorshikalgar.github.io/kerf/)**

## New
- **A new look**, made for the keyboard, with eight themes. Every part of the window can be hidden, and `F` leaves only the code.
- **Work not committed yet** (`U`): staged and not staged, in this folder or in any other worktree.
- **It follows your work.** Save, commit or switch a branch, and the screen is up to date by itself.
- **Mark files as read** (`x`). A file that changes later asks to be read again, and `v` shows only what is new.
- **Find in every changed file** (`/`), and a line for any command or file (`:`).
- **Two files or two texts**: paste twice, only the changes are shown, and Kerf names other line ends or encodings.
- **On Windows**, Kerf's own top row replaces the title bar.

## Better
- 5,000 changed files that are not committed open in about 2.5 seconds.
- A mistyped file name on the command line is said, with the name you probably meant.

## Install
**Windows**: unzip, start `kerf.exe`. If Windows warns, choose **More info**, then **Run anyway**.

**macOS**: unzip, move **Kerf.app** to Applications. The first time, right-click it and choose **Open**, or run `xattr -dr com.apple.quarantine /Applications/Kerf.app`

**Linux**: `tar xzf Kerf-*-linux-x86_64.tar.gz && ./Kerf-*/install.sh`

The new look was tried by hand on Windows. On macOS and Linux only the automatic tests ran, so please report anything that looks wrong.
