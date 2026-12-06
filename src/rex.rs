use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;

use crate::mux;

fn rex_bin() -> PathBuf {
    if let Some(dir) = std::env::var_os("REX_BIN_DIR") {
        let candidate = PathBuf::from(dir).join("rex");
        if candidate.is_file() {
            return candidate;
        }
    }
    PathBuf::from("rex")
}

fn my_block() -> Option<String> {
    std::env::var("REX_BLOCK").ok().filter(|s| !s.is_empty())
}

fn rex(args: &[&str]) -> Option<String> {
    let out = Command::new(rex_bin()).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn rex_stdin(args: &[&str], input: &str) -> Option<String> {
    let mut child = Command::new(rex_bin())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    let out = child.wait_with_output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[derive(Deserialize)]
struct SessionView {
    #[serde(default)]
    windows: Vec<Window>,
}

#[derive(Deserialize)]
struct Window {
    window_id: String,
    #[serde(default)]
    layers: Vec<Layer>,
}

#[derive(Deserialize)]
struct Layer {
    kind: String,
    #[serde(default)]
    state: Option<String>,
    layout: Option<LayoutNode>,
    #[serde(default)]
    blocks: Vec<BlockInfo>,
}

#[derive(Deserialize)]
struct BlockInfo {
    block_id: String,
    #[serde(default)]
    creator_name: String,
}

#[derive(Deserialize)]
struct LayoutNode {
    rect: [f64; 4],
    block_id: Option<String>,
    split: Option<Box<SplitNode>>,
}

#[derive(Deserialize)]
struct SplitNode {
    before: LayoutNode,
    after: LayoutNode,
}

#[derive(Deserialize)]
struct ProcessReply {
    foreground: Option<ProcessInfo>,
}

#[derive(Deserialize)]
struct ProcessInfo {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct NewLayerReply {
    #[serde(default)]
    block_ids: Vec<String>,
}

fn collect_leaves<'a>(node: &'a LayoutNode, out: &mut Vec<(&'a str, [f64; 4])>) {
    if let Some(id) = node.block_id.as_deref() {
        out.push((id, node.rect));
    }
    if let Some(split) = &node.split {
        collect_leaves(&split.before, out);
        collect_leaves(&split.after, out);
    }
}

/// Find sbar's window ID and candidate target terminal blocks in priority order:
/// 1. Non-minimized floating panes to the right of sbar (nearest first, frontmost tie-break)
/// 2. Any other non-minimized floating panes (frontmost first)
/// 3. Tiled panes to the right of sbar overlapping it vertically (nearest first, top-to-bottom)
fn candidate_blocks(view: &SessionView, me: &str) -> Option<(String, Vec<String>)> {
    let win = view
        .windows
        .iter()
        .find(|w| w.layers.iter().any(|l| l.blocks.iter().any(|b| b.block_id == me)))?;

    let terminals: HashSet<&str> = win
        .layers
        .iter()
        .flat_map(|l| l.blocks.iter())
        .filter(|b| b.creator_name.is_empty() || b.creator_name == "com.superlogical.terminal")
        .map(|b| b.block_id.as_str())
        .collect();

    let mut our_rect = None;
    let mut layer_leaves: Vec<(usize, &Layer, Vec<(&str, [f64; 4])>)> = Vec::new();
    for (idx, layer) in win.layers.iter().enumerate() {
        let mut leaves = Vec::new();
        if let Some(layout) = &layer.layout {
            collect_leaves(layout, &mut leaves);
        }
        if our_rect.is_none() {
            our_rect = leaves.iter().find(|(id, _)| *id == me).map(|(_, r)| *r);
        }
        layer_leaves.push((idx, layer, leaves));
    }

    let Some(me_rect) = our_rect else {
        return Some((win.window_id.clone(), Vec::new()));
    };
    let eps = 1e-4;
    let our_right = me_rect[0] + me_rect[2];
    let our_top = me_rect[1];
    let our_bottom = me_rect[1] + me_rect[3];

    let mut float_right: Vec<(f64, usize, f64, &str)> = Vec::new();
    let mut float_other: Vec<(usize, f64, f64, &str)> = Vec::new();
    let mut tiled_right: Vec<(f64, f64, &str)> = Vec::new();

    for (layer_idx, layer, leaves) in layer_leaves {
        if layer.kind == "tiled" {
            for (id, rect) in leaves {
                if id == me || !terminals.contains(id) {
                    continue;
                }
                let vertically_overlaps = rect[1] < our_bottom - eps && rect[1] + rect[3] > our_top + eps;
                if rect[0] >= our_right - eps && vertically_overlaps {
                    tiled_right.push((rect[0], rect[1], id));
                }
            }
        } else if layer.state.as_deref() != Some("minimized") {
            for (id, rect) in leaves {
                if id == me || !terminals.contains(id) {
                    continue;
                }
                if rect[0] >= our_right - eps {
                    float_right.push((rect[0], layer_idx, rect[1], id));
                } else {
                    float_other.push((layer_idx, rect[0], rect[1], id));
                }
            }
        }
    }

    let cmp_f = |a: f64, b: f64| a.total_cmp(&b);
    float_right.sort_by(|a, b| cmp_f(a.0, b.0).then_with(|| b.1.cmp(&a.1)).then_with(|| cmp_f(a.2, b.2)));
    float_other.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| cmp_f(a.1, b.1)).then_with(|| cmp_f(a.2, b.2)));
    tiled_right.sort_by(|a, b| cmp_f(a.0, b.0).then_with(|| cmp_f(a.1, b.1)));

    let candidates = float_right
        .into_iter()
        .map(|(_, _, _, id)| id.to_string())
        .chain(float_other.into_iter().map(|(_, _, _, id)| id.to_string()))
        .chain(tiled_right.into_iter().map(|(_, _, id)| id.to_string()))
        .collect();

    Some((win.window_id.clone(), candidates))
}

fn session_view(me: &str) -> Option<SessionView> {
    let out = rex(&["api", "call", "-s", me, "session.view"])?;
    serde_json::from_str(&out).ok()
}

fn candidates() -> Vec<String> {
    let Some(me) = my_block() else { return Vec::new() };
    let Some(view) = session_view(&me) else { return Vec::new() };
    candidate_blocks(&view, &me).map(|(_, c)| c).unwrap_or_default()
}

fn block_process(id: &str) -> Option<String> {
    let out = rex(&["block", "call", "-b", id, "process"])?;
    let reply: ProcessReply = serde_json::from_str(&out).ok()?;
    reply.foreground.map(|p| p.name).filter(|n| !n.is_empty())
}

/// Type `cmd` into the shell in block `id`, press Enter, and focus it.
fn run_in(id: &str, cmd: &str) {
    rex(&["send", "-b", id, cmd]);
    rex(&["send-key", "-b", id, "enter"]);
    rex(&["focus", id]);
}

/// Run the shell command `cmd` in a new Rex tab named `name`.
fn window(name: &str, cmd: &str, dir: &Path) {
    let dir_s = dir.to_string_lossy();
    rex(&["window", "new", name, "-c", &dir_s, "--env", "PATH", "--", "sh", "-c", cmd]);
}

/// Run `prog` on `path` in a new Rex tab named after the file.
fn new_window(prog: &str, path: &Path) {
    let dir = path.parent().unwrap_or(path);
    let cmd = format!("exec {prog} {}", mux::sh_quote(&path.to_string_lossy()));
    window(&mux::file_name(path), &cmd, dir);
}

/// Run the shell command `cmd` in a centered 80% Rex floating layer titled
/// `title`, blocking until it exits, then return focus to sbar.
fn popup(title: &str, cmd: &str, dir: &Path) {
    let Some(me) = my_block() else { return };
    let window_id = session_view(&me).and_then(|v| candidate_blocks(&v, &me)).map(|(w, _)| w);
    let mut options = serde_json::json!({
        "command": ["sh", "-c", cmd],
        "cwd": dir.to_string_lossy(),
        "exit": {
            "on_completion": true,
            "quick_exit_threshold_ms": 0,
        },
    });
    if let Ok(path_env) = std::env::var("PATH")
        && !path_env.is_empty()
    {
        options["env"] = serde_json::json!({ "PATH": path_env });
    }
    let mut req = serde_json::json!({
        "bounds": [0.1, 0.1, 0.8, 0.8],
        "focus": true,
        "layout": {
            "block": {
                "flavor": "com.superlogical.terminal.shell",
                "label": title,
                "options": options,
            }
        }
    });
    if let Some(wid) = window_id {
        req["window_id"] = serde_json::Value::String(wid);
    }
    let Some(out) = rex_stdin(&["api", "call", "-s", &me, "session.new_layer", "-"], &req.to_string()) else {
        return;
    };
    let Ok(reply) = serde_json::from_str::<NewLayerReply>(&out) else { return };
    if let Some(block_id) = reply.block_ids.first() {
        rex(&["wait", block_id]);
        rex(&["focus", &me]);
    }
}

/// Open `path` in the first usable candidate pane (floating first, then tiled
/// panes to the right of sbar):
/// - running `vim`/`nvim`/`vi` -> `:e <path>`
/// - idle shell -> `$EDITOR '<path>'`
/// - busy running anything else (agent, pager, server, other editor) -> skipped
/// Falls back to a new Rex tab if no usable pane exists.
pub fn open(path: &Path) {
    let p = path.to_string_lossy();
    for id in candidates() {
        let Some(cmd) = block_process(&id) else { continue };
        let name = mux::program(&cmd);
        if mux::EDITORS.contains(&name) {
            rex(&["send-key", "-b", &id, "escape"]);
            rex(&["send", "-b", &id, &format!(":e {}", mux::vim_escape(&p))]);
            rex(&["send-key", "-b", &id, "enter"]);
            rex(&["focus", &id]);
            return;
        }
        if mux::is_shell(&cmd) {
            run_in(&id, &format!("{} {}", mux::editor(), mux::sh_quote(&p)));
            return;
        }
    }
    open_in_window(path);
}

/// Open `path` in `$EDITOR` in a new Rex tab named after the file.
pub fn open_in_window(path: &Path) {
    new_window(&mux::editor(), path);
}

/// Edit `path` in `$EDITOR` in a floating popup layer. Blocks until closed.
pub fn edit(path: &Path) {
    let dir = path.parent().unwrap_or(path);
    let cmd = format!("exec {} {}", mux::editor(), mux::sh_quote(&path.to_string_lossy()));
    popup(&mux::file_name(path), &cmd, dir);
}

/// View `path` in `$PAGER` in the first usable candidate pane (already running
/// the pager, or an idle shell), skipping busy panes. Falls back to a new tab.
pub fn view(path: &Path) {
    let pager = mux::pager();
    let pager_prog = mux::program(&pager);
    let p = path.to_string_lossy();
    for id in candidates() {
        let Some(cmd) = block_process(&id) else { continue };
        let name = mux::program(&cmd);
        if name == pager_prog {
            rex(&["send", "-b", &id, "q"]);
            run_in(&id, &format!("{pager} {}", mux::sh_quote(&p)));
            return;
        }
        if mux::is_shell(&cmd) {
            run_in(&id, &format!("{pager} {}", mux::sh_quote(&p)));
            return;
        }
    }
    new_window(&pager, path);
}

/// Preview `path` in a floating popup layer. Blocks until closed.
pub fn preview(command: &str, args: &[String], path: &Path) {
    let dir = path.parent().unwrap_or(path);
    let cmd = format!("exec {}", mux::preview_cmd(command, args, path));
    popup(&mux::file_name(path), &cmd, dir);
}

/// Show a prebuilt `git diff` command in a floating popup layer or a new tab.
pub fn diff_with(name: &str, cmd: &str, dir: &Path, in_window: bool) {
    if in_window {
        window(name, cmd, dir);
    } else {
        popup(name, cmd, dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_ordering() {
        let json = r#"{
          "windows": [
            {
              "window_id": "window:other",
              "layers": [
                {
                  "kind": "tiled",
                  "layout": { "rect": [0, 0, 1, 1], "block_id": "block:other" },
                  "blocks": [{ "block_id": "block:other", "creator_name": "com.superlogical.terminal" }]
                }
              ]
            },
            {
              "window_id": "window:main",
              "layers": [
                {
                  "kind": "tiled",
                  "layout": {
                    "rect": [0, 0, 1, 1],
                    "split": {
                      "before": { "rect": [0, 0, 0.2, 1], "block_id": "block:sbar" },
                      "after": {
                        "rect": [0.2, 0, 0.8, 1],
                        "split": {
                          "before": { "rect": [0.2, 0, 0.5, 1], "block_id": "block:agent" },
                          "after": { "rect": [0.7, 0, 0.3, 1], "block_id": "block:zsh" }
                        }
                      }
                    }
                  },
                  "blocks": [
                    { "block_id": "block:sbar", "creator_name": "com.superlogical.terminal" },
                    { "block_id": "block:agent", "creator_name": "com.superlogical.terminal" },
                    { "block_id": "block:zsh", "creator_name": "com.superlogical.terminal" }
                  ]
                },
                {
                  "kind": "floating",
                  "state": "minimized",
                  "layout": { "rect": [0.3, 0.1, 0.5, 0.5], "block_id": "block:min" },
                  "blocks": [{ "block_id": "block:min", "creator_name": "com.superlogical.terminal" }]
                },
                {
                  "kind": "floating",
                  "layout": { "rect": [0.6, 0.1, 0.3, 0.5], "block_id": "block:float-far" },
                  "blocks": [{ "block_id": "block:float-far", "creator_name": "com.superlogical.terminal" }]
                },
                {
                  "kind": "floating",
                  "layout": { "rect": [0.25, 0.1, 0.3, 0.5], "block_id": "block:float-near" },
                  "blocks": [{ "block_id": "block:float-near", "creator_name": "com.superlogical.terminal" }]
                },
                {
                  "kind": "floating",
                  "layout": { "rect": [0.05, 0.1, 0.3, 0.5], "block_id": "block:float-left" },
                  "blocks": [{ "block_id": "block:float-left", "creator_name": "com.superlogical.terminal" }]
                }
              ]
            }
          ]
        }"#;
        let view: SessionView = serde_json::from_str(json).unwrap();
        let (wid, cands) = candidate_blocks(&view, "block:sbar").unwrap();
        assert_eq!(wid, "window:main");
        assert_eq!(
            cands,
            vec!["block:float-near", "block:float-far", "block:float-left", "block:agent", "block:zsh"]
        );
    }

    #[test]
    fn skips_non_terminal_and_non_overlapping() {
        let json = r#"{
          "windows": [
            {
              "window_id": "window:1",
              "layers": [
                {
                  "kind": "tiled",
                  "layout": {
                    "rect": [0, 0, 1, 1],
                    "split": {
                      "before": {
                        "rect": [0, 0, 0.25, 1],
                        "split": {
                          "before": { "rect": [0, 0, 0.25, 0.5], "block_id": "block:sbar" },
                          "after": { "rect": [0, 0.5, 0.25, 0.5], "block_id": "block:below" }
                        }
                      },
                      "after": {
                        "rect": [0.25, 0, 0.75, 1],
                        "split": {
                          "before": { "rect": [0.25, 0, 0.75, 0.5], "block_id": "block:right-top" },
                          "after": { "rect": [0.25, 0.5, 0.75, 0.5], "block_id": "block:right-bot" }
                        }
                      }
                    }
                  },
                  "blocks": [
                    { "block_id": "block:sbar", "creator_name": "com.superlogical.terminal" },
                    { "block_id": "block:below", "creator_name": "com.superlogical.terminal" },
                    { "block_id": "block:right-top", "creator_name": "com.superlogical.terminal" },
                    { "block_id": "block:right-bot", "creator_name": "com.superlogical.terminal" }
                  ]
                },
                {
                  "kind": "floating",
                  "layout": { "rect": [0.3, 0.1, 0.5, 0.5], "block_id": "block:fs" },
                  "blocks": [{ "block_id": "block:fs", "creator_name": "com.superlogical.fs" }]
                }
              ]
            }
          ]
        }"#;
        let view: SessionView = serde_json::from_str(json).unwrap();
        let (_, cands) = candidate_blocks(&view, "block:sbar").unwrap();
        // block:fs is not a terminal; block:below is below sbar; block:right-bot doesn't vertically overlap sbar
        assert_eq!(cands, vec!["block:right-top"]);
    }
}
