use std::io::{self, Write};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use ratatui::style::Color;

use crate::{rex, tmux};

pub(crate) const EDITORS: [&str; 3] = ["vim", "nvim", "vi"];

const SHELLS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ash", "ksh", "mksh", "tcsh", "csh", "nu", "elvish",
    "xonsh", "pwsh", "ion", "yash",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    Tmux,
    Rex,
    None,
}

/// Detect the active multiplexer. `TMUX` takes precedence over `REX_BLOCK` so
/// running tmux nested inside a Rex pane targets tmux.
pub fn backend() -> Backend {
    let set = |k| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    if set("TMUX") {
        Backend::Tmux
    } else if set("REX_BLOCK") {
        Backend::Rex
    } else {
        Backend::None
    }
}

/// Whether a focus-gained theme refresh should be rechecked on the next
/// keypress (for tmux background hooks that switch light/dark mode).
pub fn needs_focus_recheck() -> bool {
    backend() == Backend::Tmux
}

/// Quote for a POSIX shell.
pub(crate) fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Escape for a vim `:e` argument.
pub(crate) fn vim_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if " \\|\"%#<>[]{}*?$'`&;()".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

pub(crate) fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The editor command: `$EDITOR`, or `vim` when it's unset or empty.
pub(crate) fn editor() -> String {
    std::env::var("EDITOR").ok().filter(|e| !e.trim().is_empty()).unwrap_or_else(|| "vim".into())
}

/// The pager command: `$PAGER`, or `less -R` when it's unset or empty.
pub(crate) fn pager() -> String {
    std::env::var("PAGER").ok().filter(|p| !p.trim().is_empty()).unwrap_or_else(|| "less -R".into())
}

/// The program name a pane running `cmd` reports: `/usr/bin/less -R` is `less`.
pub(crate) fn program(cmd: &str) -> &str {
    let first = cmd.split_whitespace().next().unwrap_or_default();
    first.rsplit('/').next().unwrap_or(first)
}

/// Whether a pane running `cmd` is busy in vim or in `$EDITOR`.
pub(crate) fn editing(cmd: &str) -> bool {
    let name = program(cmd);
    EDITORS.contains(&name) || name == program(&editor())
}

/// Whether `cmd` is an interactive shell (so typing a command into its pane is safe).
pub(crate) fn is_shell(cmd: &str) -> bool {
    let name = program(cmd).trim_start_matches('-');
    if name.is_empty() {
        return false;
    }
    if SHELLS.contains(&name) {
        return true;
    }
    std::env::var("SHELL").ok().is_some_and(|s| program(&s) == name)
}

/// The shell command for previewing `path`: every word quoted, file last.
pub(crate) fn preview_cmd(command: &str, args: &[String], path: &Path) -> String {
    let mut words = vec![sh_quote(command)];
    words.extend(args.iter().map(|a| sh_quote(a)));
    words.push(sh_quote(&path.to_string_lossy()));
    words.join(" ")
}

/// The directory to run git in for `path`: the path itself if it's a directory.
pub(crate) fn git_dir(path: &Path) -> &Path {
    if path.is_dir() { path } else { path.parent().unwrap_or(path) }
}

/// Whether `git diff HEAD` has anything to show for `path`, or git's
/// complaint (such as not being in a repository) if it can't tell.
pub(crate) fn has_changes(path: &Path) -> Result<bool, String> {
    let git = |args: &[&str]| {
        Command::new("git").arg("-C").arg(git_dir(path)).args(args).arg(path).output().map_err(|e| format!("git: {e}"))
    };
    let complaint = |out: std::process::Output| {
        let err = String::from_utf8_lossy(&out.stderr);
        let line = err.lines().next().unwrap_or("git diff failed");
        line.trim_start_matches("fatal: ").split(" (").next().unwrap_or(line).to_string()
    };
    // outside a repository git diff quietly compares files instead (--no-index)
    let out = git(&["rev-parse", "--show-toplevel", "--"])?;
    if !out.status.success() {
        return Err(complaint(out));
    }
    let out = git(&["diff", "--quiet", "HEAD", "--"])?;
    match out.status.code() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(complaint(out)),
    }
}

/// The shell command showing `git diff HEAD` for `path` in `pager`. Piping
/// into the pager ourselves keeps git's default `less -F` from quitting, and
/// closing the popup, when the diff fits on one screen.
pub(crate) fn diff_cmd(path: &Path, pager: &str) -> String {
    let dir = sh_quote(&git_dir(path).to_string_lossy());
    format!("git -C {dir} diff --color=always HEAD -- {} | {pager}", sh_quote(&path.to_string_lossy()))
}

pub fn open(path: &Path) {
    match backend() {
        Backend::Tmux => tmux::open(path),
        Backend::Rex => rex::open(path),
        Backend::None => {}
    }
}

pub fn open_in_window(path: &Path) {
    match backend() {
        Backend::Tmux => tmux::open_in_window(path),
        Backend::Rex => rex::open_in_window(path),
        Backend::None => {}
    }
}

pub fn edit(path: &Path) {
    match backend() {
        Backend::Tmux => tmux::edit(path),
        Backend::Rex => rex::edit(path),
        Backend::None => {}
    }
}

pub fn view(path: &Path) {
    match backend() {
        Backend::Tmux => tmux::view(path),
        Backend::Rex => rex::view(path),
        Backend::None => {}
    }
}

pub fn preview(command: &str, args: &[String], path: &Path) {
    match backend() {
        Backend::Tmux => tmux::preview(command, args, path),
        Backend::Rex => rex::preview(command, args, path),
        Backend::None => {}
    }
}

pub fn diff(path: &Path, in_window: bool) -> Result<(), String> {
    if !has_changes(path)? {
        return Err("no changes".into());
    }
    let cmd = diff_cmd(path, &pager());
    let name = format!("diff {}", file_name(path));
    let dir = git_dir(path);
    match backend() {
        Backend::Tmux => tmux::diff_with(&name, &cmd, in_window),
        Backend::Rex => rex::diff_with(&name, &cmd, dir, in_window),
        Backend::None => {}
    }
    Ok(())
}

pub fn copy(path: &Path) -> bool {
    match backend() {
        Backend::Tmux => tmux::copy(path),
        Backend::Rex | Backend::None => copy_osc52(path),
    }
}

/// Selection row background: tmux's `mode-style` when inside tmux, otherwise
/// automatically derived from the terminal's background colour (OSC 11) or
/// light/dark colour scheme (`CSI ?996n`). Must be called while raw mode is
/// active if querying the terminal.
pub fn selection_bg() -> Option<Color> {
    match backend() {
        Backend::Tmux => tmux::selection_bg().or_else(term_selection_bg),
        Backend::Rex | Backend::None => term_selection_bg(),
    }
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

/// Copy `path` to the system clipboard via OSC 52. Rex intercepts OSC 52 and
/// updates the connected client's clipboard, even across remote hosts.
fn copy_osc52(path: &Path) -> bool {
    let encoded = base64_encode(path.to_string_lossy().as_bytes());
    let mut out = io::stdout().lock();
    write!(out, "\x1b]52;c;{encoded}\x07").is_ok() && out.flush().is_ok()
}

/// Query the terminal for its colour scheme (`CSI ?996n`) and background colour
/// (`OSC 11;?`), followed by a Primary Device Attributes (`CSI c`) sentinel so
/// we return as soon as the terminal answers instead of waiting for a timeout.
#[cfg(unix)]
fn term_selection_bg() -> Option<Color> {
    let stdin_fd = libc::STDIN_FILENO;
    let stdout_fd = libc::STDOUT_FILENO;
    if unsafe { libc::isatty(stdin_fd) != 1 || libc::isatty(stdout_fd) != 1 } {
        return None;
    }
    // Don't race with already-queued user input.
    if poll_readable(stdin_fd, 0) {
        return None;
    }
    {
        let mut out = io::stdout().lock();
        if out.write_all(b"\x1b[?996n\x1b]11;?\x1b\\\x1b[c").is_err() || out.flush().is_err() {
            return None;
        }
    }
    let deadline = Instant::now() + Duration::from_millis(60);
    let mut buf = Vec::with_capacity(128);
    let mut tmp = [0u8; 64];
    while buf.len() < 512 {
        let Some(rem) = deadline.checked_duration_since(Instant::now()) else { break };
        let ms = rem.as_millis().min(60) as i32;
        if !poll_readable(stdin_fd, ms) {
            break;
        }
        let n = unsafe { libc::read(stdin_fd, tmp.as_mut_ptr().cast(), tmp.len()) };
        if n <= 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n as usize]);
        if has_da1(&buf) {
            break;
        }
    }
    parse_term_selection(&buf)
}

#[cfg(not(unix))]
fn term_selection_bg() -> Option<Color> {
    None
}

#[cfg(unix)]
fn poll_readable(fd: i32, timeout_ms: i32) -> bool {
    let mut pfd = libc::pollfd { fd, events: libc::POLLIN, revents: 0 };
    let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    rc > 0 && (pfd.revents & libc::POLLIN) != 0
}

/// Whether `buf` contains a Primary Device Attributes reply (`ESC [ ? ... c`).
fn has_da1(buf: &[u8]) -> bool {
    let mut i = 0;
    while i + 3 < buf.len() {
        if buf[i] == 0x1b && buf[i + 1] == b'[' && buf[i + 2] == b'?' {
            let mut j = i + 3;
            while j < buf.len() && (buf[j].is_ascii_digit() || buf[j] == b';') {
                j += 1;
            }
            if j > i + 3 && j < buf.len() && buf[j] == b'c' {
                return true;
            }
        }
        i += 1;
    }
    false
}

/// Derive a subtle selection background from a terminal's OSC 11 or CSI ?997
/// reply. Prefers OSC 11 (exact RGB background) and falls back to CSI ?997
/// (light/dark scheme).
fn parse_term_selection(buf: &[u8]) -> Option<Color> {
    if let Some((r, g, b)) = parse_osc11(buf) {
        return Some(selection_from_bg(r, g, b));
    }
    match parse_color_scheme(buf)? {
        true => Some(Color::Indexed(238)),
        false => Some(Color::Indexed(250)),
    }
}

/// Parse `\x1b]11;rgb:RRRR/GGGG/BBBB` (terminated by BEL or ST) into 8-bit RGB.
fn parse_osc11(buf: &[u8]) -> Option<(u8, u8, u8)> {
    const PREFIX: &[u8] = b"\x1b]11;rgb:";
    let start = buf.windows(PREFIX.len()).position(|w| w == PREFIX)? + PREFIX.len();
    let rest = &buf[start..];
    let end = rest.iter().position(|&b| b == 0x07 || b == 0x1b)?;
    let s = std::str::from_utf8(&rest[..end]).ok()?;
    let mut parts = s.split('/');
    let r = parse_xcolor_channel(parts.next()?)?;
    let g = parse_xcolor_channel(parts.next()?)?;
    let b = parse_xcolor_channel(parts.next()?)?;
    if parts.next().is_some() {
        return None;
    }
    Some((r, g, b))
}

/// Scale a 1-to-4 hex digit XParseColor channel to 8 bits.
fn parse_xcolor_channel(hex: &str) -> Option<u8> {
    if hex.is_empty() || hex.len() > 4 {
        return None;
    }
    let v = u16::from_str_radix(hex, 16).ok()?;
    Some(match hex.len() {
        1 => (v * 0x11) as u8,
        2 => v as u8,
        3 => (v >> 4) as u8,
        4 => (v >> 8) as u8,
        _ => unreachable!(),
    })
}

/// Compute a harmonious selection highlight by nudging the background slightly
/// lighter on dark themes and slightly darker on light themes.
fn selection_from_bg(r: u8, g: u8, b: u8) -> Color {
    let lum = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
    let blend = |c: u8, target: u8, pct: u16| -> u8 {
        let c = c as i32;
        let t = target as i32;
        (c + ((t - c) * pct as i32 + if t >= c { 50 } else { -50 }) / 100).clamp(0, 255) as u8
    };
    if lum < 128.0 {
        Color::Rgb(blend(r, 255, 14), blend(g, 255, 14), blend(b, 255, 14))
    } else {
        Color::Rgb(blend(r, 0, 12), blend(g, 0, 12), blend(b, 0, 12))
    }
}

/// Parse `CSI ?997;1n` (dark -> `Some(true)`) or `CSI ?997;2n` (light -> `Some(false)`).
fn parse_color_scheme(buf: &[u8]) -> Option<bool> {
    if buf.windows(9).any(|w| w == b"\x1b[?997;1n") {
        Some(true)
    } else if buf.windows(9).any(|w| w == b"\x1b[?997;2n") {
        Some(false)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pager_program() {
        assert_eq!(program("less -R"), "less");
        assert_eq!(program("/usr/bin/less"), "less");
        assert_eq!(program("bat --paging=always"), "bat");
    }

    #[test]
    fn shell_detection() {
        assert!(is_shell("zsh"));
        assert!(is_shell("-zsh"));
        assert!(is_shell("/bin/bash"));
        assert!(is_shell("fish"));
        assert!(!is_shell("vim"));
        assert!(!is_shell("antigravity"));
        assert!(!is_shell("less"));
        assert!(!is_shell(""));
    }

    #[test]
    fn diff_command() {
        assert_eq!(
            diff_cmd(Path::new("/r/a b.rs"), "less -R"),
            "git -C '/r' diff --color=always HEAD -- '/r/a b.rs' | less -R"
        );
    }

    #[test]
    fn diff_status() {
        let dir = std::env::temp_dir().join(format!("sbar-test-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(has_changes(&dir).is_err()); // not a repository
        let git = |args: &[&str]| {
            assert!(Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap().status.success());
        };
        git(&["init", "-q"]);
        std::fs::write(dir.join("f"), "a\n").unwrap();
        git(&["add", "f"]);
        git(&["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", "init"]);
        assert_eq!(has_changes(&dir.join("f")), Ok(false));
        std::fs::write(dir.join("f"), "b\n").unwrap();
        assert_eq!(has_changes(&dir.join("f")), Ok(true));
        assert_eq!(has_changes(&dir), Ok(true));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn preview_command() {
        assert_eq!(preview_cmd("less", &[], Path::new("/a/b c.txt")), "'less' '/a/b c.txt'");
        assert_eq!(
            preview_cmd("bat", &["--style=plain".into()], Path::new("it's")),
            r"'bat' '--style=plain' 'it'\''s'"
        );
    }

    #[test]
    fn base64() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"/Users/a/b.rs"), "L1VzZXJzL2EvYi5ycw==");
    }

    #[test]
    fn term_theme_parsing() {
        assert!(has_da1(b"\x1b[?997;1n\x1b[?62;22c"));
        assert!(!has_da1(b"\x1b[?997;1n"));

        // Dark theme via OSC 11 (e.g. #1e1e2e)
        let dark_reply = b"\x1b[?997;1n\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\\x1b[?62c";
        assert_eq!(parse_osc11(dark_reply), Some((0x1e, 0x1e, 0x2e)));
        assert_eq!(parse_term_selection(dark_reply), Some(Color::Rgb(62, 62, 75)));

        // Light theme via OSC 11 (#ffffff with BEL terminator)
        let light_reply = b"\x1b]11;rgb:ffff/ffff/ffff\x07\x1b[?62c";
        assert_eq!(parse_osc11(light_reply), Some((255, 255, 255)));
        assert_eq!(parse_term_selection(light_reply), Some(Color::Rgb(224, 224, 224)));

        // Fallback to CSI ?997 when OSC 11 isn't answered
        assert_eq!(parse_term_selection(b"\x1b[?997;1n\x1b[?62c"), Some(Color::Indexed(238)));
        assert_eq!(parse_term_selection(b"\x1b[?997;2n\x1b[?62c"), Some(Color::Indexed(250)));
        assert_eq!(parse_term_selection(b"\x1b[?62c"), None);
    }
}
