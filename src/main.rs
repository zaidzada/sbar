mod config;
mod git;
mod mux;
mod rex;
mod tmux;
mod tree;

use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{
    self, DisableFocusChange, DisableMouseCapture, EnableFocusChange, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
    MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph};
use ratatui::{DefaultTerminal, Frame};

use config::Config;
use tree::{Kind, Node, Row};

const KEYS: [(&str, &str); 27] = [
    ("j / ↓", "move down"),
    ("k / ↑", "move up"),
    ("g / Home", "go to top"),
    ("G / End", "go to bottom"),
    ("^d / ^u", "down / up 10 rows"),
    ("h / ←", "fold / go to parent"),
    ("l / →", "unfold / step in"),
    ("Space", "toggle dir / preview"),
    ("Tab", "toggle fold"),
    ("Enter", "toggle dir / open"),
    ("o", "open in editor pane"),
    ("O", "open in new window"),
    ("e", "edit in popup"),
    ("p", "view in pager pane"),
    ("d", "git diff in popup"),
    ("D", "git diff in new window"),
    ("s", "git stage / unstage"),
    ("c", "copy path"),
    ("E", "expand all 1 level"),
    ("C", "collapse all"),
    ("r", "refresh tree and git"),
    (".", "toggle dotfiles"),
    ("click", "select, toggle dir"),
    ("dbl-click", "open file"),
    ("wheel", "scroll"),
    ("?", "toggle this help"),
    ("q / Esc", "quit"),
];

struct App {
    config: Config,
    root: Node,
    rows: Vec<Row>,
    cursor: usize,
    show_hidden: bool,
    list: ListState,
    list_height: u16,
    last_click: Option<(Instant, usize)>,
    help: bool,
    quit: bool,
    /// Shown in the footer until the next key or click.
    message: Option<String>,
    /// Background of the selected row (from tmux's `mode-style`, or detected from the terminal).
    selection: Color,
    /// `None` outside a git work tree, which hides the gutter.
    git: Option<git::Status>,
}

impl App {
    fn new(dir: PathBuf, config: Config) -> Self {
        let mut root = Node::new(dir);
        root.expand(&config.ignore);
        let mut app = App { config, root, rows: Vec::new(), cursor: 0, show_hidden: true, list: ListState::default(), list_height: 0, last_click: None, help: false, quit: false, message: None, selection: SELECTION_FALLBACK, git: None };
        app.refresh_git();
        app.rebuild();
        app
    }

    fn rebuild(&mut self) {
        self.rows = self.root.rows(self.show_hidden);
        self.cursor = self.cursor.min(self.rows.len() - 1);
    }

    fn current(&self) -> &Row {
        &self.rows[self.cursor]
    }

    fn select_path(&mut self, path: &std::path::Path) {
        if let Some(i) = self.rows.iter().position(|r| r.path == path) {
            self.cursor = i;
        }
    }

    fn move_by(&mut self, delta: isize) {
        self.cursor = self.cursor.saturating_add_signed(delta).min(self.rows.len() - 1);
    }

    fn set_expanded(&mut self, expanded: bool) {
        let path = self.current().path.clone();
        if let Some(n) = self.root.find_mut(&path) {
            if expanded { n.expand(&self.config.ignore) } else { n.collapse() }
        }
        self.rebuild();
    }

    fn goto_parent(&mut self) {
        if let Some(parent) = self.current().path.parent().map(|p| p.to_path_buf()) {
            self.select_path(&parent);
        }
    }

    fn fold(&mut self) {
        let row = self.current();
        if row.is_dir && row.expanded && self.cursor != 0 {
            self.set_expanded(false);
        } else {
            self.goto_parent();
        }
    }

    fn unfold(&mut self) {
        let row = self.current();
        if row.is_dir && row.expanded {
            self.move_by(1);
        } else if row.is_dir {
            self.set_expanded(true);
        }
    }

    fn expand_level(&mut self) {
        let path = self.current().path.clone();
        self.root.expand_next_level(self.show_hidden, &self.config.ignore);
        self.rebuild();
        self.select_path(&path);
    }

    fn collapse_all(&mut self) {
        let path = self.current().path.clone();
        self.root.collapse_all();
        self.rebuild();
        // keep the cursor on the top-level ancestor of where it was
        let top = match path.strip_prefix(&self.root.path).ok().and_then(|p| p.components().next()) {
            Some(first) => self.root.path.join(first),
            None => self.root.path.clone(),
        };
        self.select_path(&top);
    }

    fn toggle(&mut self) {
        let row = self.current();
        if row.is_dir && self.cursor != 0 {
            self.set_expanded(!row.expanded);
        }
    }

    fn activate(&mut self) {
        if self.current().is_dir {
            self.toggle();
        } else {
            mux::open(&self.current().path);
        }
    }

    fn preview(&mut self) {
        let row = self.current();
        if row.is_dir {
            self.toggle();
        } else {
            let p = &self.config.preview;
            mux::preview(&p.command, &p.args, &row.path);
        }
    }

    fn edit_file(&mut self) {
        let row = self.current();
        if !row.is_dir {
            // the popup blocks until the editor quits, so the file may have changed
            mux::edit(&row.path);
            self.refresh_git();
        }
    }

    fn view_file(&mut self) {
        let row = self.current();
        if !row.is_dir {
            mux::view(&row.path);
        }
    }

    fn open_file(&mut self, in_window: bool) {
        let row = self.current();
        if row.is_dir {
            return;
        }
        if in_window {
            mux::open_in_window(&row.path);
        } else {
            mux::open(&row.path);
        }
    }

    fn diff(&mut self, in_window: bool) {
        if let Err(msg) = mux::diff(&self.current().path, in_window) {
            self.message = Some(msg);
        }
    }

    /// Unstage what is fully staged, and stage anything else.
    fn toggle_stage(&mut self) {
        let row = self.current();
        let mark = self.git.as_ref().and_then(|g| g.get(&row.path));
        let result = match mark {
            None if self.git.is_some() => Err("no changes".into()),
            Some(m) if m.staged => git::unstage(&row.path).map(|()| "unstaged"),
            // outside a repository, let git say so
            _ => git::stage(&row.path).map(|()| "staged"),
        };
        self.message = Some(match result {
            Ok(done) => format!("{done} {}", row.name),
            Err(msg) => msg,
        });
        self.refresh_git();
    }

    fn copy_path(&mut self) {
        let ok = mux::copy(&self.current().path);
        self.message = Some(if ok { "copied path" } else { "copy failed" }.into());
    }

    fn refresh(&mut self) {
        let path = self.current().path.clone();
        self.root.load(&self.config.ignore);
        self.refresh_git();
        self.refresh_selection();
        self.rebuild();
        self.select_path(&path);
    }

    fn refresh_git(&mut self) {
        self.git = git::Status::load(&self.root.path);
    }

    fn refresh_selection(&mut self) {
        if let Some(bg) = mux::selection_bg() {
            self.selection = bg;
        }
    }

    fn on_key(&mut self, key: KeyEvent) {
        self.message = None;
        if self.help {
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
                self.quit = true;
            }
            self.help = false;
            return;
        }
        if key.modifiers.contains(KeyModifiers::CONTROL) {
            match key.code {
                KeyCode::Char('c') => self.quit = true,
                KeyCode::Char('d') => self.move_by(10),
                KeyCode::Char('u') => self.move_by(-10),
                _ => {}
            }
            return;
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('j') | KeyCode::Down => self.move_by(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_by(-1),
            KeyCode::Char('g') | KeyCode::Home => self.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => self.cursor = self.rows.len() - 1,
            KeyCode::Char('h') | KeyCode::Left => self.fold(),
            KeyCode::Char('l') | KeyCode::Right => self.unfold(),
            KeyCode::Char(' ') => self.preview(),
            KeyCode::Tab => self.toggle(),
            KeyCode::Enter => self.activate(),
            KeyCode::Char('E') => self.expand_level(),
            KeyCode::Char('C') => self.collapse_all(),
            KeyCode::Char('?') => self.help = true,
            KeyCode::Char('o') => self.open_file(false),
            KeyCode::Char('O') => self.open_file(true),
            KeyCode::Char('e') => self.edit_file(),
            KeyCode::Char('p') => self.view_file(),
            KeyCode::Char('d') => self.diff(false),
            KeyCode::Char('D') => self.diff(true),
            KeyCode::Char('c') => self.copy_path(),
            KeyCode::Char('s') => self.toggle_stage(),
            KeyCode::Char('r') => self.refresh(),
            KeyCode::Char('.') => {
                let path = self.current().path.clone();
                self.show_hidden = !self.show_hidden;
                self.rebuild();
                self.select_path(&path);
            }
            _ => {}
        }
    }

    fn on_mouse(&mut self, m: MouseEvent) {
        if matches!(m.kind, MouseEventKind::Down(_)) {
            self.message = None;
        }
        if self.help {
            if matches!(m.kind, MouseEventKind::Down(_)) {
                self.help = false;
            }
            return;
        }
        match m.kind {
            MouseEventKind::ScrollDown => self.move_by(3),
            MouseEventKind::ScrollUp => self.move_by(-3),
            MouseEventKind::Down(MouseButton::Left) => self.click(m.row),
            _ => {}
        }
    }

    fn click(&mut self, y: u16) {
        if y >= self.list_height {
            return;
        }
        let idx = self.list.offset() + y as usize;
        if idx >= self.rows.len() {
            return;
        }
        let double = matches!(self.last_click, Some((t, i)) if i == idx && t.elapsed() < Duration::from_millis(400));
        self.last_click = if double { None } else { Some((Instant::now(), idx)) };
        self.cursor = idx;
        if self.current().is_dir {
            if !double {
                self.toggle();
            }
        } else if double {
            mux::open(&self.current().path);
        }
    }

    fn draw(&mut self, frame: &mut Frame) {
        let items: Vec<ListItem> = self
            .rows
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let fold = if !r.is_dir { "" } else if r.expanded { "▾ " } else { "▸ " };
                let mut style = kind_style(r.kind);
                let mut suffix = Style::new();
                if i > 0 && r.name.starts_with('.') {
                    style = style.add_modifier(Modifier::DIM);
                    suffix = suffix.add_modifier(Modifier::DIM);
                    if r.kind == Kind::File {
                        style = style.fg(Color::DarkGray);
                    }
                }
                let mut spans = Vec::new();
                if let Some(git) = &self.git {
                    spans.push(match git.get(&r.path) {
                        Some(m) => Span::styled(format!("{} ", m.symbol()), mark_style(m)),
                        None => Span::raw("  "),
                    });
                }
                spans.extend([
                    Span::styled(r.prefix.clone(), Style::new().fg(Color::DarkGray)),
                    // keep a sticky/setuid background off the fold arrow, as ls would
                    Span::styled(fold, Style { bg: None, ..style }),
                    Span::styled(r.name.clone(), style),
                    Span::styled(r.kind.marker().map(String::from).unwrap_or_default(), suffix),
                ]);
                ListItem::new(Line::from(spans))
            })
            .collect();
        self.list.select(Some(self.cursor));
        let list = List::new(items).highlight_style(Style::new().bg(self.selection));
        let area: Rect = frame.area();
        let [list_area, footer_area] = Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(area);
        self.list_height = list_area.height;
        frame.render_stateful_widget(list, list_area, &mut self.list);
        let footer = match &self.message {
            Some(m) => Line::from(m.as_str()),
            None => footer_line(self.git.as_ref().map(|g| &g.branch), footer_area.width),
        };
        frame.render_widget(Paragraph::new(footer).style(Style::new().fg(Color::DarkGray)), footer_area);
        if self.help {
            draw_help(frame, area);
        }
    }
}

/// Name colours following the default GNU `ls` `LS_COLORS`.
fn kind_style(kind: Kind) -> Style {
    let bold = |c| Style::new().fg(c).add_modifier(Modifier::BOLD);
    let on = |fg, bg| Style::new().fg(fg).bg(bg);
    match kind {
        Kind::File => Style::new(),
        Kind::Dir => bold(Color::Blue),
        Kind::Symlink => bold(Color::Cyan),
        Kind::BrokenLink => bold(Color::Red),
        Kind::Exec => bold(Color::Green),
        Kind::Fifo => Style::new().fg(Color::Yellow),
        Kind::Socket => bold(Color::Magenta),
        Kind::Device => bold(Color::Yellow),
        // ratatui's Gray is ANSI 37 ("white"); its White is bright white
        Kind::Setuid => on(Color::Gray, Color::Red),
        Kind::Setgid => on(Color::Black, Color::Yellow),
        Kind::Sticky => on(Color::Gray, Color::Blue),
        Kind::OtherWritable => on(Color::Blue, Color::Green),
        Kind::StickyOtherWritable => on(Color::Black, Color::Green),
    }
}

/// Gutter colours as `git status` uses them: green for staged, red for
/// anything left to stage.
fn mark_style(mark: git::Mark) -> Style {
    match mark.change {
        git::Change::Conflict => Style::new().fg(Color::Magenta).add_modifier(Modifier::BOLD),
        _ if mark.staged => Style::new().fg(Color::Green),
        _ => Style::new().fg(Color::Red),
    }
}

/// The footer: the branch and its ahead/behind counts on the left, the help
/// hint on the right. The branch name gives way first when the pane is narrow.
fn footer_line(branch: Option<&git::Branch>, width: u16) -> Line<'static> {
    const HELP: &str = "? help";
    let Some(b) = branch else { return Line::from(HELP) };
    let mut counts = String::new();
    if b.ahead > 0 {
        counts.push_str(&format!(" ↑{}", b.ahead));
    }
    if b.behind > 0 {
        counts.push_str(&format!(" ↓{}", b.behind));
    }
    let width = width as usize;
    let room = width.saturating_sub(HELP.len() + 1 + counts.chars().count());
    let name: String = if b.name.chars().count() <= room {
        b.name.clone()
    } else {
        b.name.chars().take(room.saturating_sub(1)).chain((room > 0).then_some('…')).collect()
    };
    let pad = width.saturating_sub(name.chars().count() + counts.chars().count() + HELP.len());
    Line::from(vec![
        Span::raw(name),
        // the counts in the terminal's own colour, so they stand out from the grey
        Span::styled(counts, Style::new().fg(Color::Reset)),
        Span::raw(" ".repeat(pad)),
        Span::raw(HELP),
    ])
}

fn draw_help(frame: &mut Frame, area: Rect) {
    let key_w = KEYS.iter().map(|(k, _)| k.chars().count()).max().unwrap_or(0);
    let lines: Vec<Line> = KEYS
        .iter()
        .map(|(k, d)| {
            Line::from(vec![
                Span::styled(format!("{k:<key_w$}  "), Style::new().fg(Color::Yellow)),
                Span::raw(*d),
            ])
        })
        .collect();
    let w = (lines.iter().map(|l| l.width()).max().unwrap_or(0) as u16 + 4).min(area.width);
    let h = (lines.len() as u16 + 2).min(area.height);
    let popup = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    let block = Block::new().borders(Borders::ALL).title(" help ");
    frame.render_widget(Clear, popup);
    frame.render_widget(Paragraph::new(lines).block(block), popup);
}

/// Selected-row background when neither tmux nor the terminal gives us one.
const SELECTION_FALLBACK: Color = Color::Indexed(250);

fn run(terminal: &mut DefaultTerminal, app: &mut App) -> io::Result<()> {
    // A light/dark switch flips tmux's theme from a background hook when the
    // terminal regains focus, so re-read the colour on focus and again on the
    // next keypress in case the hook hadn't finished yet.
    let mut recheck = false;
    // Skip redrawing on ignored events like FocusLost: ratatui still writes SGR
    // resets and hide-cursor sequences, which trips tmux's monitor-activity.
    let mut redraw = true;
    while !app.quit {
        if redraw {
            terminal.draw(|f| app.draw(f))?;
            redraw = false;
        }
        match event::read()? {
            Event::FocusGained => {
                // files may have changed in the editor pane while we were away
                app.refresh_git();
                app.refresh_selection();
                recheck = mux::needs_focus_recheck();
                redraw = true;
            }
            Event::Key(key) if key.kind == KeyEventKind::Press => {
                if recheck {
                    app.refresh_selection();
                    recheck = false;
                }
                app.on_key(key);
                redraw = true;
            }
            Event::Mouse(m)
                if matches!(m.kind, MouseEventKind::Down(_) | MouseEventKind::ScrollDown | MouseEventKind::ScrollUp) =>
            {
                app.on_mouse(m);
                redraw = true;
            }
            Event::Resize(_, _) => redraw = true,
            _ => {}
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let arg = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let dir = arg.canonicalize()?;
    let config = config::load().map_err(io::Error::other)?;
    let mut app = App::new(dir, config);
    let mut terminal = ratatui::init();
    // ratatui's panic hook restores the terminal but knows nothing about mouse capture or focus reporting
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(io::stdout(), DisableMouseCapture, DisableFocusChange);
        prev_hook(info);
    }));
    // query selection colour once raw mode is on, before mouse/focus events start
    app.refresh_selection();
    execute!(io::stdout(), EnableMouseCapture, EnableFocusChange)?;
    let result = run(&mut terminal, &mut app);
    let _ = execute!(io::stdout(), DisableMouseCapture, DisableFocusChange);
    ratatui::restore();
    result
}
