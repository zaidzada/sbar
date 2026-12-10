# sbar

A minimal, `tree`-style file browser meant to live in a tmux or [Rex](https://www.superlogical.com/rex) sidebar pane. Navigate the tree, fold and unfold directories, and open files in your editor in the pane to the right (or in a new window/tab).

Written in Rust with [ratatui](https://ratatui.rs).

## Install

Download a prebuilt binary for your platform from the [latest release](https://github.com/zaidzada/sbar/releases/latest):

```sh
# macOS (Apple Silicon)
curl -fsSL https://github.com/zaidzada/sbar/releases/latest/download/sbar-aarch64-apple-darwin.tar.gz | tar -xz -C ~/.local/bin

# macOS (Intel)
curl -fsSL https://github.com/zaidzada/sbar/releases/latest/download/sbar-x86_64-apple-darwin.tar.gz | tar -xz -C ~/.local/bin

# Linux (x86_64)
curl -fsSL https://github.com/zaidzada/sbar/releases/latest/download/sbar-x86_64-unknown-linux-musl.tar.gz | tar -xz -C ~/.local/bin

# Linux (ARM64)
curl -fsSL https://github.com/zaidzada/sbar/releases/latest/download/sbar-aarch64-unknown-linux-musl.tar.gz | tar -xz -C ~/.local/bin
```

Make sure `~/.local/bin` exists and is in your `PATH` (or extract to another directory in `PATH`, such as `/usr/local/bin`). Run `sbar [DIR]` (defaults to the current directory).

## Build

```sh
cargo build --release
```

The binary is `target/release/sbar`. Run `sbar [DIR]` (defaults to the current directory).

## tmux setup

Add a binding that opens sbar as a 35-column sidebar on the left, then reload your config:

```tmux
bind e split-window -hb -l 35 -c "#{pane_current_path}" "/path/to/sbar/target/release/sbar"
set -g mouse on   # needed for mouse support
```

## Rex setup

sbar detects Rex automatically via `$REX_BLOCK` (and still uses tmux when `$TMUX` is set, including tmux nested inside Rex). Open sbar as a 20% left sidebar from any Rex pane:

```sh
rex split -b "$REX_BLOCK" --split=left --ratio 20 --label sbar -c "$PWD" -- /path/to/sbar/target/release/sbar
```

## Keys

Press `?` in sbar to see this list.

| Key | Action |
| --- | --- |
| `j` / `↓`, `k` / `↑` | move down / up |
| `g` / `Home`, `G` / `End` | go to top / bottom |
| `Ctrl-d` / `Ctrl-u` | down / up 10 rows |
| `h` / `←` | fold directory, or jump to parent |
| `l` / `→` | unfold directory, or step into it |
| `Space` | toggle directory / preview file in a popup |
| `Tab` | toggle fold |
| `Enter` | toggle directory / open file |
| `o` | open file in `$EDITOR` (default `vim`) in the pane to the right |
| `O` | open file in `$EDITOR` in a new window/tab named after the file |
| `e` | edit file in `$EDITOR` in a popup |
| `p` | view file in `$PAGER` (default `less -R`) in the pane to the right |
| `d` | show `git diff HEAD` for the file or directory in a popup |
| `D` | show `git diff HEAD` in a new window/tab |
| `s` | stage / unstage the file, or everything below the directory |
| `c` | copy the absolute path to the clipboard |
| `E` | expand all visible folders one level, leaving dot folders closed |
| `C` | collapse all folders |
| `r` | refresh the tree and git status |
| `.` | show / hide dotfiles (shown, dimmed, by default) |
| `?` | toggle help |
| `q` / `Esc` | quit |

### Mouse

Click selects a row and toggles a folder, double-click opens a file, and the wheel scrolls. Requires `set -g mouse on` in tmux.

## Colours and markers

Names are coloured like GNU `ls` with its default `LS_COLORS`, using the terminal's ANSI palette:

| Type | Colour | Marker |
| --- | --- | --- |
| directory | bold blue | `▸` / `▾` |
| symlink | bold cyan | `@` |
| broken symlink | bold red | `@` |
| executable | bold green | `*` |
| named pipe | yellow | `\|` |
| socket | bold magenta | `=` |
| block / character device | bold yellow | |
| setuid / setgid file | white on red / black on yellow | `*` |
| sticky / other-writable / both directory | white on blue / blue on green / black on green | `▸` / `▾` |
| regular file | terminal default | |

Markers after the name follow `ls -F`, except that directories keep their fold arrow instead of a trailing `/`. A symlink to a directory is cyan with `@`, and still folds like a directory. Dotfiles are dimmed.

## Git gutter

Inside a git work tree, a column to the left of the tree shows each entry's status, from `git status --porcelain`. The letter says what changed:

| Mark | Meaning |
| --- | --- |
| `M` | modified or deleted |
| `A` | added, or renamed or copied to here |
| `?` | untracked |
| `U` | merge conflict (bold magenta) |

and the colour says whether it is staged, as `git status` colours it: green when all of the change is in the index, red when there is anything left to stage (so a file with both staged and unstaged edits is red, and `?` is always red).

A directory shows the most important change below it (`U` over `M` over `A` over `?`), green only if everything below it is staged. Everything inside an untracked directory is `?`. Ignored files are left unmarked. The footer shows the current branch (`HEAD` when detached), with `↑n` for commits ahead of its upstream and `↓n` for commits behind, as of your last fetch; sbar never fetches. In a narrow pane the branch name is shortened first.

The status and branch are re-read at startup, on `r`, when the sidebar regains focus, and after `e` closes. Outside a work tree there is no gutter; inside one, only the repository holding sbar's root is read, so nested repositories and submodules aren't marked.

## How files are opened

`o`, `Enter` and double-click on a file target a floating pane in sbar's window if there is one (the nearest one to the right of sbar, if any are), and otherwise the pane to the right of sbar. sbar never creates persistent floating panes; open one yourself (tmux 3.8+ or Rex floating layers) to have files land there:

- if it is running `vim`/`nvim`/`vi`, sbar sends `:e <file>`
- if it is a shell, sbar types `$EDITOR '<file>'` (`vim` if `$EDITOR` is unset) and presses Enter
- in Rex, panes busy running something else (such as an agent, dev server, pager, or another editor) are skipped in favour of the next usable pane to the right; if no usable pane exists, the file opens in a new tab
- in tmux, if the target pane is busy in another editor, or there is no pane to the right, the file opens in a new window

Focus then moves to the pane (or window/tab) holding the file.

`O` always opens a new window/tab named after the file.

`p` views the file in `$PAGER`, or `less -R` if it is unset, in that same target pane. If that pane is already running the pager, sbar quits it first; if it is busy (or in tmux, running an editor), or there is no usable pane to the right, the file opens in a new window/tab instead.

`e` edits the file in `$EDITOR` in a popup (tmux `display-popup` or a centered 80% Rex floating layer), for a quick change without leaving the sidebar; the popup closes when you quit the editor.

`d` shows the staged and unstaged changes to the selected file, or to everything below a directory, as `git diff HEAD` piped into the pager, in a popup like `Space`'s. `D` shows the same in a new window/tab. With nothing to show, or outside a git repository, the footer says so instead. Untracked files have no diff.

`s` toggles whether the selected file, or everything below a directory, is staged, going by its gutter mark: a green mark is unstaged with `git reset`, anything else (red, including new and deleted files) is staged with `git add`, so a half-staged file is staged in full first. With no changes, or if git refuses, as for an ignored file or outside a repository, the footer says why.

`c` copies the selected path to the clipboard: in tmux via `set-buffer -w` (passed to the system clipboard when `set-clipboard` is `on` or `external`), and in Rex (or a plain terminal) via OSC 52, which Rex forwards to the connected client's clipboard.

`Space` on a file previews it in a popup covering 80% of the window, running `less` by default; quit the previewer to close the popup. The command and its arguments are set under `[preview]` in the config.

The selected-row highlight follows tmux's `mode-style` when running in tmux, and otherwise automatically adapts to the terminal's background colour (`OSC 11`) or light/dark colour scheme (`CSI ?996n`).

## Config

sbar reads `~/.config/sbar/config.toml` (or `$XDG_CONFIG_HOME/sbar/config.toml`) if it exists:

```toml
# Names of files and directories to leave out of the tree.
# Default: [".DS_Store"]. Setting it replaces the default.
ignore = [".DS_Store", ".git", "target", "node_modules"]

# Command run by Space to preview a file in a tmux popup. The file is passed
# as the last argument. Default: command = "less", args = [].
[preview]
command = "bat"
args = ["--paging=always", "--style=plain"]
```

Ignore names are matched exactly against each entry's file name. An unknown key or invalid TOML is an error at startup.

## Development

```sh
cargo test
```

Layout: `src/config.rs` (config file), `src/tree.rs` (tree model, fold state, guide prefixes), `src/git.rs` (git status for the gutter), `src/mux.rs` (multiplexer dispatch, shared helpers, OSC 52 copy, terminal theme detection), `src/tmux.rs` (tmux CLI backend), `src/rex.rs` (Rex CLI/API backend), `src/main.rs` (state, keys, mouse, rendering).

## Roadmap

See [TODO.md](TODO.md).
