//! Tabbed terminal companion for Surf: Nav (Navbar + Favourites), Scripts, and Logs.
use alloc::{
    borrow::ToOwned,
    collections::VecDeque,
    format,
    string::String,
    vec,
    vec::Vec,
};
use core::time::Duration;
use crossterm::io::{self, Write};

use crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{
        self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind,
        KeyModifiers,
    },
    execute, queue,
    style::{Attribute, Color, Print, ResetColor, SetAttribute, SetBackgroundColor, SetForegroundColor},
    terminal::{
        self, Clear, ClearType, DisableLineWrap, EnableLineWrap, EnterAlternateScreen,
        LeaveAlternateScreen,
    },
};
use trueos::vshell::{self, TerminalLease, TerminalParkingTicket, TerminalReentry};

use crate::shellio;

/// Favourites embedded from the crate-local `fav.json`. Keeping this file in
/// the Surf crate removes the duplicate copy that used to live in the kernel
/// startup manifest.
const EMBEDDED_FAVOURITES: &[u8] = include_bytes!("../fav.json");

const TAB_LABELS: [&str; 3] = ["1 Nav", "2 Scripts", "3 Logs"];

const MAX_LOG_LINES: usize = 256;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct CellStyle {
    foreground: Option<u8>,
    background: Option<u8>,
    bold: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Cell {
    glyph: char,
    style: CellStyle,
}

impl Default for Cell {
    fn default() -> Self {
        Self {
            glyph: ' ',
            style: CellStyle::default(),
        }
    }
}

/// Retained terminal cells. Frame builders still describe the complete desired
/// screen, but only differences reach the real terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Screen {
    cols: usize,
    rows: usize,
    cells: Vec<Cell>,
    cursor_col: usize,
    cursor_row: usize,
    cursor_visible: bool,
    current_style: CellStyle,
}

impl Screen {
    fn new(cols: usize, rows: usize) -> Self {
        Self {
            cols,
            rows,
            cells: vec![Cell::default(); cols.saturating_mul(rows)],
            cursor_col: 0,
            cursor_row: 0,
            cursor_visible: true,
            current_style: CellStyle::default(),
        }
    }

    fn from_ansi(cols: usize, rows: usize, bytes: &[u8]) -> io::Result<Self> {
        let mut screen = Self::new(cols, rows);
        screen.apply_ansi(bytes)?;
        Ok(screen)
    }

    fn apply_ansi(&mut self, bytes: &[u8]) -> io::Result<()> {
        let mut index = 0;
        while index < bytes.len() {
            if bytes[index] == 0x1b && bytes.get(index + 1) == Some(&b'[') {
                let mut end = index + 2;
                while end < bytes.len() && !(0x40..=0x7e).contains(&bytes[end]) {
                    end += 1;
                }
                if end == bytes.len() {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "incomplete terminal escape"));
                }
                self.apply_csi(&bytes[index + 2..end], bytes[end]);
                index = end + 1;
                continue;
            }
            let start = index;
            while index < bytes.len() && !(bytes[index] == 0x1b && bytes.get(index + 1) == Some(&b'[')) {
                index += 1;
            }
            let text = core::str::from_utf8(&bytes[start..index])
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "terminal text is not UTF-8"))?;
            for character in text.chars() {
                self.put(character);
            }
        }
        Ok(())
    }

    fn put(&mut self, glyph: char) {
        if self.cols == 0 || self.rows == 0 {
            return;
        }
        if self.cursor_col < self.cols && self.cursor_row < self.rows {
            self.cells[self.cursor_row * self.cols + self.cursor_col] = Cell {
                glyph,
                style: self.current_style,
            };
        }
        if self.cursor_col + 1 < self.cols {
            self.cursor_col += 1;
        }
    }

    fn apply_csi(&mut self, params: &[u8], command: u8) {
        match command {
            b'H' => {
                let value = core::str::from_utf8(params).unwrap_or("");
                let mut parts = value.split(';');
                let row = parts.next().and_then(|part| part.parse::<usize>().ok()).unwrap_or(1);
                let col = parts.next().and_then(|part| part.parse::<usize>().ok()).unwrap_or(1);
                self.cursor_row = row.saturating_sub(1).min(self.rows.saturating_sub(1));
                self.cursor_col = col.saturating_sub(1).min(self.cols.saturating_sub(1));
            }
            b'J' if params == b"2" => self.cells.fill(Cell::default()),
            b'm' => self.apply_sgr(params),
            b'l' if params == b"?25" => self.cursor_visible = false,
            b'h' if params == b"?25" => self.cursor_visible = true,
            _ => {}
        }
    }

    fn apply_sgr(&mut self, params: &[u8]) {
        let value = core::str::from_utf8(params).unwrap_or("");
        let mut parts = value.split(';');
        while let Some(part) = parts.next() {
            match part.parse::<u8>().unwrap_or(0) {
                0 => self.current_style = CellStyle::default(),
                1 => self.current_style.bold = true,
                22 => self.current_style.bold = false,
                38 if parts.next() == Some("5") => {
                    self.current_style.foreground = parts.next().and_then(|part| part.parse().ok());
                }
                39 => self.current_style.foreground = None,
                48 if parts.next() == Some("5") => {
                    self.current_style.background = parts.next().and_then(|part| part.parse().ok());
                }
                49 => self.current_style.background = None,
                _ => {}
            }
        }
    }
}

fn screen_color(index: Option<u8>) -> Color {
    index.map_or(Color::Reset, Color::AnsiValue)
}

fn emit_style(out: &mut impl Write, active: &mut CellStyle, desired: CellStyle) -> io::Result<()> {
    if *active == desired {
        return Ok(());
    }
    if active.bold != desired.bold {
        queue!(
            out,
            SetAttribute(if desired.bold {
                Attribute::Bold
            } else {
                Attribute::NormalIntensity
            })
        )?;
    }
    if active.foreground != desired.foreground {
        queue!(out, SetForegroundColor(screen_color(desired.foreground)))?;
    }
    if active.background != desired.background {
        queue!(out, SetBackgroundColor(screen_color(desired.background)))?;
    }
    *active = desired;
    Ok(())
}

/// Emit changed cells only. A whole-screen clear is reserved for the first
/// frame and for a dimension change; status and content updates move to their
/// changed runs and repaint exactly those cells.
fn paint_screen_diff(previous: Option<&Screen>, desired: &Screen, out: &mut impl Write) -> io::Result<()> {
    let resized = previous.is_none_or(|previous| {
        previous.cols != desired.cols || previous.rows != desired.rows
    });
    if resized {
        queue!(out, Clear(ClearType::All))?;
    }

    let blank = Cell::default();
    let mut active = CellStyle::default();
    for row in 0..desired.rows {
        let mut col = 0;
        while col < desired.cols {
            let index = row * desired.cols + col;
            let old = if resized {
                blank
            } else {
                previous.unwrap().cells[index]
            };
            if old == desired.cells[index] {
                col += 1;
                continue;
            }

            let start = col;
            while col < desired.cols {
                let index = row * desired.cols + col;
                let old = if resized {
                    blank
                } else {
                    previous.unwrap().cells[index]
                };
                if old == desired.cells[index] {
                    break;
                }
                col += 1;
            }
            queue!(out, MoveTo(start as u16, row as u16))?;
            let mut text = String::new();
            for cell in &desired.cells[row * desired.cols + start..row * desired.cols + col] {
                if active != cell.style {
                    if !text.is_empty() {
                        queue!(out, Print(&text))?;
                        text.clear();
                    }
                    emit_style(out, &mut active, cell.style)?;
                }
                text.push(cell.glyph);
            }
            if !text.is_empty() {
                queue!(out, Print(&text))?;
            }
        }
    }

    let cursor_changed = previous.is_none_or(|previous| {
        previous.cursor_visible != desired.cursor_visible
            || (desired.cursor_visible
                && (previous.cursor_col != desired.cursor_col
                    || previous.cursor_row != desired.cursor_row))
    });
    let changed = resized || active != CellStyle::default() || cursor_changed
        || previous.is_none_or(|previous| previous.cells != desired.cells);
    if changed {
        queue!(out, ResetColor)?;
    }
    if desired.cursor_visible {
        if changed {
            queue!(
                out,
                MoveTo(desired.cursor_col as u16, desired.cursor_row as u16),
                Show
            )?;
        }
    } else if cursor_changed {
        queue!(out, Hide)?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Nav,
    Scripts,
    Logs,
}

impl Tab {
    fn index(self) -> usize {
        match self {
            Tab::Nav => 0,
            Tab::Scripts => 1,
            Tab::Logs => 2,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scheme {
    Https,
    Http,
}

impl Scheme {
    fn toggle(self) -> Self {
        match self {
            Scheme::Https => Scheme::Http,
            Scheme::Http => Scheme::Https,
        }
    }

    fn badge(self) -> &'static str {
        match self {
            Scheme::Https => "HTTPS",
            Scheme::Http => "HTTP ",
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Scheme::Https => "https://",
            Scheme::Http => "http://",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NavFocus {
    Navbar,
    Favourites,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Bookmark {
    pub label: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ScriptSummary {
    pub origin: String,
    pub kind: String,
    pub inline_bytes: Option<usize>,
    pub node_count: usize,
}

pub(super) enum Command {
    Url(String),
    Run,
    Scripts,
    Script(String),
    Exit,
}

pub(super) struct Console {
    lease: Option<TerminalLease>,
    parked: Option<TerminalParkingTicket>,
    raw: bool,
    tab: Tab,
    nav_focus: NavFocus,
    scheme: Scheme,
    bookmarks: Vec<Bookmark>,
    bookmark_selected: usize,
    bookmark_scroll: usize,
    scripts: Vec<ScriptSummary>,
    scripts_page_url: String,
    scripts_sync_key: (u64, usize, bool),
    script_selected: usize,
    script_scroll: usize,
    history: VecDeque<String>,
    log_scroll: usize,
    log_follow: bool,
    status_line: Option<(String, bool)>,
    input: String,
    input_overflow: bool,
    script: Option<shellio::ScriptInput>,
    page_url: String,
    screen: Option<Screen>,
    dirty: bool,
}

fn parse_favourites(bytes: &[u8]) -> Vec<Bookmark> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(bytes) else {
        return Vec::new();
    };
    let Some(entries) = value.as_array() else {
        return Vec::new();
    };
    let mut bookmarks = Vec::with_capacity(entries.len());
    for entry in entries {
        let (Some(label), Some(url)) = (
            entry.get("label").and_then(|value| value.as_str()),
            entry.get("url").and_then(|value| value.as_str()),
        ) else {
            continue;
        };
        if label.is_empty() || url.is_empty() {
            continue;
        }
        bookmarks.push(Bookmark {
            label: label.to_owned(),
            url: url.to_owned(),
        });
    }
    bookmarks
}

fn seed_bookmarks() -> Vec<Bookmark> {
    parse_favourites(EMBEDDED_FAVOURITES)
}

fn resolve_nav_url(raw_input: &str, scheme: Scheme) -> String {
    let trimmed = raw_input.trim();
    if trimmed.contains("://") {
        trimmed.to_owned()
    } else {
        let stripped = trimmed.trim_start_matches('/');
        format!("{}{}", scheme.prefix(), stripped)
    }
}

fn scheme_from_url(url: &str) -> Option<Scheme> {
    if url.starts_with("https://") {
        Some(Scheme::Https)
    } else if url.starts_with("http://") {
        Some(Scheme::Http)
    } else {
        None
    }
}

fn strip_scheme(url: &str) -> &str {
    url.strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
        .unwrap_or(url)
}

impl Console {
    fn new(lease: Option<TerminalLease>) -> Self {
        Self {
            lease,
            parked: None,
            raw: false,
            tab: Tab::Nav,
            nav_focus: NavFocus::Navbar,
            scheme: Scheme::Https,
            bookmarks: seed_bookmarks(),
            bookmark_selected: 0,
            bookmark_scroll: 0,
            scripts: Vec::new(),
            scripts_page_url: String::new(),
            scripts_sync_key: (0, 0, false),
            script_selected: 0,
            script_scroll: 0,
            history: VecDeque::new(),
            log_scroll: 0,
            log_follow: true,
            status_line: None,
            input: String::new(),
            input_overflow: false,
            script: None,
            page_url: String::new(),
            screen: None,
            dirty: true,
        }
    }

    pub fn start() -> io::Result<Option<Self>> {
        let lease = match vshell::terminal_initial_lease() {
            Ok(lease) => lease,
            Err(vshell::TerminalLeaseError::Unsupported) => return Ok(None),
            Err(error) => return Err(lease_error(error)),
        };
        let mut console = Self::new(Some(lease));
        console.activate()?;
        Ok(Some(console))
    }

    pub fn scripts_sync_key(&self) -> (u64, usize, bool) {
        self.scripts_sync_key
    }

    pub fn set_page_url(&mut self, page_url: &str) {
        if self.page_url != page_url {
            self.page_url = page_url.to_owned();
            self.dirty = true;
        }
    }

    pub fn set_scripts(
        &mut self,
        sync_key: (u64, usize, bool),
        page_url: &str,
        scripts: Vec<ScriptSummary>,
    ) {
        self.scripts_sync_key = sync_key;
        if self.scripts_page_url != page_url || self.scripts != scripts {
            self.scripts_page_url = page_url.to_owned();
            self.scripts = scripts;
            if self.script_selected >= self.scripts.len() {
                self.script_selected = self.scripts.len().saturating_sub(1);
            }
            if self.script_scroll > self.script_selected {
                self.script_scroll = self.script_selected;
            }
            self.dirty = true;
        }
    }

    fn set_status(&mut self, text: impl Into<String>, is_error: bool) {
        let status = Some((text.into(), is_error));
        if self.status_line != status {
            self.status_line = status;
            self.dirty = true;
        }
    }

    fn activate(&mut self) -> io::Result<()> {
        terminal::enable_raw_mode()?;
        self.raw = true;
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            DisableLineWrap,
            EnableBracketedPaste,
            Hide
        )?;
        #[cfg(any(unix, target_os = "trueos"))]
        event::discard_buffered_input()?;
        self.screen = None;
        self.dirty = true;
        self.draw()?;
        self.lease
            .as_ref()
            .expect("active console lease")
            .acknowledge_ready()
            .map_err(lease_error)
    }

    fn restore(&mut self) -> io::Result<()> {
        if !self.raw {
            return Ok(());
        }
        let screen = execute!(
            io::stdout(),
            ResetColor,
            Show,
            DisableBracketedPaste,
            EnableLineWrap,
            LeaveAlternateScreen
        );
        let raw = terminal::disable_raw_mode();
        self.raw = false;
        self.screen = None;
        screen.and(raw)
    }

    fn park(&mut self) -> io::Result<()> {
        #[cfg(any(unix, target_os = "trueos"))]
        let _ = event::discard_buffered_input();
        let restored = self.restore();
        if let Some(lease) = self.lease.take() {
            self.parked = Some(lease.release_to_shell().map_err(lease_error)?);
        }
        self.input.clear();
        self.input_overflow = false;
        self.script = None;
        restored
    }

    fn is_text_editing(&self) -> bool {
        (self.tab == Tab::Nav && self.nav_focus == NavFocus::Navbar)
            || (self.tab == Tab::Scripts && self.script.is_some())
    }

    /// Poll terminal RX only; Winit keeps ownership of browser-window events.
    pub fn poll(&mut self) -> io::Result<Vec<Command>> {
        for line in shellio::take_output() {
            self.receive_output(line);
        }
        if let Some(ticket) = &self.parked {
            match ticket.poll_reentry().map_err(lease_error)? {
                TerminalReentry::Pending => return Ok(Vec::new()),
                TerminalReentry::Ready(lease) => {
                    self.parked = None;
                    self.lease = Some(lease);
                    self.activate()?;
                }
            }
        }
        let mut commands = Vec::new();
        for _ in 0..32 {
            if !event::poll(Duration::ZERO)? {
                break;
            }
            match event::read()? {
                Event::Resize(_, _) => self.dirty = true,
                Event::Paste(text) => {
                    self.handle_paste(&text);
                    self.dirty = true;
                }
                Event::Key(key) if key.kind != KeyEventKind::Release => {
                    if self.handle_key(key.code, key.modifiers, &mut commands)? {
                        break;
                    }
                    self.dirty = true;
                }
                _ => {}
            }
        }
        if self.raw && self.dirty {
            self.draw()?;
        }
        Ok(commands)
    }

    fn receive_output(&mut self, line: String) {
        if self.history.len() == MAX_LOG_LINES {
            self.history.pop_front();
            self.log_scroll = self.log_scroll.saturating_sub(1);
        }
        let lower = line.to_ascii_lowercase();
        let is_err = lower.contains("failed")
            || lower.contains("error")
            || lower.contains("rejected")
            || lower.contains("enter an https")
            || lower.contains("wait for the page")
            || lower.contains("no page is loaded")
            || lower.contains("exceeds")
            || lower.contains("too long");
        if is_err {
            self.set_status(line.clone(), true);
        } else if line.starts_with("surf: downloading ")
            || line.starts_with("surf: page scripts")
            || line.starts_with("surf: opening ")
            || line.starts_with("surf: download accepted")
        {
            self.set_status(line.clone(), false);
        }
        self.history.push_back(line);
        if self.log_follow {
            self.log_scroll = self.history.len().saturating_sub(1);
        }
        // Frame diagnostics and other background output only change the screen
        // when the Logs tab is visible. Their status changes already marked the
        // console dirty through set_status above.
        if self.tab == Tab::Logs {
            self.dirty = true;
        }
    }

    fn handle_paste(&mut self, text: &str) {
        if let Some(script) = &mut self.script {
            script.append(&core::mem::take(&mut self.input));
            script.append(text);
            self.tab = Tab::Scripts;
            return;
        }
        let text = text.trim_matches(['\r', '\n']);
        if text.contains('\n') || text.contains('\r') {
            self.set_status("use Scripts -> p before pasting a multiline script", true);
            shellio::line("surf: use :paste before pasting a multiline script");
        } else if self.input.len().saturating_add(text.len()) <= 4096 {
            let clean: String = text
                .chars()
                .filter(|character| !character.is_control())
                .collect();
            if let Some(scheme) = scheme_from_url(&clean) {
                self.scheme = scheme;
                self.input.clear();
                self.input.push_str(strip_scheme(&clean));
            } else {
                self.input.push_str(&clean);
            }
            self.tab = Tab::Nav;
            self.nav_focus = NavFocus::Navbar;
        } else {
            self.input_overflow = true;
        }
    }

    /// Returns `true` when polling should stop for this tick (exit or shell park).
    fn handle_key(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
        commands: &mut Vec<Command>,
    ) -> io::Result<bool> {
        if modifiers.contains(KeyModifiers::CONTROL) {
            match code {
                KeyCode::Char('q' | 'Q') => {
                    commands.push(Command::Exit);
                    return Ok(true);
                }
                KeyCode::Char('c' | 'C') => {
                    self.input.clear();
                    self.input_overflow = false;
                    self.script = None;
                    self.status_line = None;
                    return Ok(false);
                }
                KeyCode::Char('u' | 'U') => {
                    self.input.clear();
                    self.input_overflow = false;
                    return Ok(false);
                }
                KeyCode::Char('l' | 'L') => {
                    self.tab = Tab::Nav;
                    self.nav_focus = NavFocus::Navbar;
                    return Ok(false);
                }
                KeyCode::Char('s' | 'S') => {
                    self.scheme = self.scheme.toggle();
                    return Ok(false);
                }
                KeyCode::Char('1') => {
                    self.tab = Tab::Nav;
                    return Ok(false);
                }
                KeyCode::Char('2') => {
                    self.tab = Tab::Scripts;
                    return Ok(false);
                }
                KeyCode::Char('3') => {
                    self.tab = Tab::Logs;
                    return Ok(false);
                }
                _ => return Ok(false),
            }
        }

        if modifiers.contains(KeyModifiers::ALT) {
            match code {
                KeyCode::Char('1') => {
                    self.tab = Tab::Nav;
                    return Ok(false);
                }
                KeyCode::Char('2') => {
                    self.tab = Tab::Scripts;
                    return Ok(false);
                }
                KeyCode::Char('3') => {
                    self.tab = Tab::Logs;
                    return Ok(false);
                }
                _ => {}
            }
        }

        match code {
            KeyCode::F(1) => {
                self.tab = Tab::Nav;
                return Ok(false);
            }
            KeyCode::F(2) => {
                self.tab = Tab::Scripts;
                return Ok(false);
            }
            KeyCode::F(3) => {
                self.tab = Tab::Logs;
                return Ok(false);
            }
            KeyCode::F(4) => {
                self.scheme = self.scheme.toggle();
                return Ok(false);
            }
            KeyCode::Esc => {
                self.park()?;
                return Ok(true);
            }
            _ => {}
        }

        if !self.is_text_editing() {
            match code {
                KeyCode::Char('1') => {
                    self.tab = Tab::Nav;
                    return Ok(false);
                }
                KeyCode::Char('2') => {
                    self.tab = Tab::Scripts;
                    return Ok(false);
                }
                KeyCode::Char('3') => {
                    self.tab = Tab::Logs;
                    return Ok(false);
                }
                _ => {}
            }
        }

        match self.tab {
            Tab::Nav => self.handle_nav_key(code, commands),
            Tab::Scripts => self.handle_scripts_key(code, commands),
            Tab::Logs => self.handle_logs_key(code),
        }
        Ok(false)
    }

    fn handle_nav_key(&mut self, code: KeyCode, commands: &mut Vec<Command>) {
        match self.nav_focus {
            NavFocus::Navbar => match code {
                KeyCode::Tab | KeyCode::BackTab => {
                    self.scheme = self.scheme.toggle();
                }
                KeyCode::Down => {
                    if !self.bookmarks.is_empty() {
                        self.nav_focus = NavFocus::Favourites;
                    }
                }
                KeyCode::Backspace => {
                    self.input.pop();
                    self.input_overflow = false;
                }
                KeyCode::Enter => {
                    self.submit_nav_input(commands);
                }
                KeyCode::Char(character) if !character.is_control() => {
                    if self.input.len() + character.len_utf8() <= 4096 && !self.input_overflow {
                        self.input.push(character);
                    } else {
                        self.input_overflow = true;
                    }
                }
                _ => {}
            },
            NavFocus::Favourites => match code {
                KeyCode::Tab | KeyCode::BackTab => {
                    self.nav_focus = NavFocus::Navbar;
                }
                KeyCode::Up => {
                    if self.bookmark_selected == 0 {
                        self.nav_focus = NavFocus::Navbar;
                    } else {
                        self.bookmark_selected -= 1;
                    }
                }
                KeyCode::Down => {
                    if self.bookmark_selected + 1 < self.bookmarks.len() {
                        self.bookmark_selected += 1;
                    }
                }
                KeyCode::Home => {
                    self.bookmark_selected = 0;
                }
                KeyCode::End => {
                    self.bookmark_selected = self.bookmarks.len().saturating_sub(1);
                }
                KeyCode::PageUp => {
                    self.bookmark_selected = self.bookmark_selected.saturating_sub(4);
                }
                KeyCode::PageDown => {
                    if !self.bookmarks.is_empty() {
                        self.bookmark_selected =
                            (self.bookmark_selected + 4).min(self.bookmarks.len() - 1);
                    }
                }
                KeyCode::Char('s' | 'S') => {
                    self.scheme = self.scheme.toggle();
                }
                KeyCode::Char('i' | 'I' | '/') => {
                    self.nav_focus = NavFocus::Navbar;
                }
                KeyCode::Enter => {
                    if let Some(bookmark) = self.bookmarks.get(self.bookmark_selected).cloned() {
                        if let Some(scheme) = scheme_from_url(&bookmark.url) {
                            self.scheme = scheme;
                        }
                        self.input = strip_scheme(&bookmark.url).to_owned();
                        self.submit_url(&bookmark.url, commands);
                    }
                }
                _ => {}
            },
        }
    }

    fn handle_scripts_key(&mut self, code: KeyCode, commands: &mut Vec<Command>) {
        if self.script.is_some() {
            match code {
                KeyCode::Backspace => {
                    self.input.pop();
                    self.input_overflow = false;
                }
                KeyCode::Enter => {
                    self.submit_script_line(commands);
                }
                KeyCode::Char(character) if !character.is_control() => {
                    if self.input.len() + character.len_utf8() <= shellio::MAX_SCRIPT_BYTES
                        && !self.input_overflow
                    {
                        self.input.push(character);
                    } else {
                        self.input_overflow = true;
                    }
                }
                _ => {}
            }
            return;
        }

        match code {
            KeyCode::Up => {
                self.script_selected = self.script_selected.saturating_sub(1);
            }
            KeyCode::Down => {
                if self.script_selected + 1 < self.scripts.len() {
                    self.script_selected += 1;
                }
            }
            KeyCode::Home => {
                self.script_selected = 0;
            }
            KeyCode::End => {
                self.script_selected = self.scripts.len().saturating_sub(1);
            }
            KeyCode::PageUp => {
                self.script_selected = self.script_selected.saturating_sub(4);
            }
            KeyCode::PageDown => {
                if !self.scripts.is_empty() {
                    self.script_selected = (self.script_selected + 4).min(self.scripts.len() - 1);
                }
            }
            KeyCode::Char('r' | 'R') => {
                commands.push(Command::Run);
            }
            KeyCode::Char('p' | 'P') => {
                self.script = Some(shellio::ScriptInput::default());
                self.input.clear();
                self.input_overflow = false;
            }
            KeyCode::Char('l' | 'L') => {
                commands.push(Command::Scripts);
            }
            _ => {}
        }
    }

    fn handle_logs_key(&mut self, code: KeyCode) {
        let last = self.history.len().saturating_sub(1);
        match code {
            KeyCode::Up => {
                self.log_follow = false;
                self.log_scroll = self.log_scroll.saturating_sub(1);
            }
            KeyCode::Down => {
                if self.log_scroll < last {
                    self.log_scroll += 1;
                }
                if self.log_scroll >= last {
                    self.log_follow = true;
                }
            }
            KeyCode::PageUp => {
                self.log_follow = false;
                self.log_scroll = self.log_scroll.saturating_sub(10);
            }
            KeyCode::PageDown => {
                self.log_scroll = (self.log_scroll + 10).min(last);
                if self.log_scroll >= last {
                    self.log_follow = true;
                }
            }
            KeyCode::Home => {
                self.log_follow = false;
                self.log_scroll = 0;
            }
            KeyCode::End => {
                self.log_follow = true;
                self.log_scroll = last;
            }
            KeyCode::Char('c' | 'C') => {
                self.history.clear();
                self.log_scroll = 0;
                self.log_follow = true;
                self.status_line = None;
            }
            _ => {}
        }
    }

    fn submit_nav_input(&mut self, commands: &mut Vec<Command>) {
        let input = core::mem::take(&mut self.input);
        let overflow = core::mem::take(&mut self.input_overflow);
        if overflow {
            self.set_status("URL is too long", true);
            shellio::line("surf: URL is too long");
            return;
        }
        match input.trim() {
            "" => {}
            ":run" => commands.push(Command::Run),
            ":scripts" => {
                self.tab = Tab::Scripts;
                commands.push(Command::Scripts);
            }
            ":paste" => {
                self.tab = Tab::Scripts;
                self.script = Some(shellio::ScriptInput::default());
            }
            ":logs" => {
                self.tab = Tab::Logs;
            }
            raw => {
                let candidate = resolve_nav_url(raw, self.scheme);
                if let Some(scheme) = scheme_from_url(&candidate) {
                    self.scheme = scheme;
                }
                self.input = strip_scheme(&candidate).to_owned();
                self.submit_url(&candidate, commands);
            }
        }
    }

    fn submit_url(&mut self, candidate: &str, commands: &mut Vec<Command>) {
        match shellio::page_url(candidate) {
            Ok(url) => {
                self.set_status(format!("opening {url}"), false);
                commands.push(Command::Url(url));
            }
            Err(error) => {
                let message = format!("surf: {error}");
                self.set_status(message.clone(), true);
                shellio::line(&message);
            }
        }
    }

    fn submit_script_line(&mut self, commands: &mut Vec<Command>) {
        let input = core::mem::take(&mut self.input);
        let overflow = core::mem::take(&mut self.input_overflow);
        if overflow {
            self.script = None;
            self.set_status("script exceeds 64 KiB; paste was discarded", true);
            shellio::line("surf: script exceeds 64 KiB; paste was discarded");
        } else if input.trim() == ":cancel" {
            self.script = None;
            self.set_status("script paste discarded", false);
        } else if input.trim() == ":end" {
            match self.script.take().expect("paste mode").finish() {
                Ok(source) => {
                    self.set_status("pasted script queued", false);
                    commands.push(Command::Script(source));
                }
                Err(error) => {
                    let message = format!("surf: {error}");
                    self.set_status(message.clone(), true);
                    shellio::line(&message);
                }
            }
        } else {
            let script = self.script.as_mut().expect("paste mode");
            script.append(&input);
            script.append("\n");
        }
    }

    fn draw(&mut self) -> io::Result<()> {
        let (cols, rows) = terminal::size()?;
        if cols == 0 || rows == 0 {
            return Ok(());
        }
        let width = cols as usize;
        let height = rows as usize;
        let mut frame = Vec::new();
        queue!(
            frame,
            Hide,
            ResetColor,
            MoveTo(0, 0),
            Clear(ClearType::All)
        )?;

        self.draw_header(&mut frame, width)?;
        if height >= 2 {
            self.draw_tabs(&mut frame, width)?;
        }

        let body_y: u16 = if height >= 6 { 3 } else { 2 };
        let footer_rows: usize = if height >= 8 { 2 } else { 1 };
        let body_h = height.saturating_sub(body_y as usize + footer_rows);

        if body_h > 0 {
            match self.tab {
                Tab::Nav => self.draw_nav(&mut frame, body_y, width, body_h)?,
                Tab::Scripts => self.draw_scripts(&mut frame, body_y, width, body_h)?,
                Tab::Logs => self.draw_logs(&mut frame, body_y, width, body_h)?,
            }
        }

        let footer_y = rows.saturating_sub(footer_rows as u16);
        self.draw_footer(&mut frame, footer_y, width, footer_rows)?;

        // Restore hardware cursor when editing text.
        if self.tab == Tab::Nav && self.nav_focus == NavFocus::Navbar && body_h >= 3 {
            let prefix_len = 1 + 7 + 4; // " " + " HTTPS " + " ://"
            let inner_w = width.saturating_sub(2);
            let input_avail = inner_w.saturating_sub(prefix_len);
            let visible_chars = self.input.chars().count().min(input_avail);
            let cx = (1 + prefix_len + visible_chars).min(width.saturating_sub(2));
            queue!(frame, MoveTo(cx as u16, body_y + 1), Show)?;
        } else if self.tab == Tab::Scripts && self.script.is_some() && body_h >= 3 {
            let composer_h = 3usize.min(body_h);
            let composer_y = body_y + body_h.saturating_sub(composer_h) as u16;
            let prefix = "js> ";
            let inner_w = width.saturating_sub(2);
            let input_avail = inner_w.saturating_sub(prefix.len());
            let visible_chars = self.input.chars().count().min(input_avail);
            let cx = (1 + prefix.len() + visible_chars).min(width.saturating_sub(2));
            queue!(frame, MoveTo(cx as u16, composer_y + 1), Show)?;
        }

        queue!(frame, ResetColor)?;
        let desired = Screen::from_ansi(width, height, &frame)?;
        let mut output = Vec::new();
        paint_screen_diff(self.screen.as_ref(), &desired, &mut output)?;
        if !output.is_empty() {
            let mut console = io::stdout();
            console.write_all(&output)?;
            console.flush()?;
        }
        self.screen = Some(desired);
        self.dirty = false;
        Ok(())
    }

    fn draw_header(&self, out: &mut impl Write, width: usize) -> io::Result<()> {
        let badge = " SURF ";
        queue!(
            out,
            MoveTo(0, 0),
            SetForegroundColor(Color::Black),
            SetBackgroundColor(Color::Cyan),
            SetAttribute(Attribute::Bold),
            Print(badge),
            ResetColor
        )?;
        let rest_w = width.saturating_sub(badge.chars().count());
        if rest_w == 0 {
            return Ok(());
        }
        let page_info = if self.page_url.is_empty() {
            "no page loaded"
        } else {
            self.page_url.as_str()
        };
        let suffix = match self.tab {
            Tab::Nav => format!("  {}  ·  {}", self.scheme.badge().trim(), page_info),
            Tab::Scripts => format!("  {} scripts  ·  {}", self.scripts.len(), page_info),
            Tab::Logs => format!(
                "  {} lines  ·  {}",
                self.history.len(),
                if self.log_follow { "LIVE" } else { "SCROLLED" }
            ),
        };
        queue!(
            out,
            SetForegroundColor(Color::White),
            Print(clip(&suffix, rest_w)),
            ResetColor
        )?;
        Ok(())
    }

    fn draw_tabs(&self, out: &mut impl Write, width: usize) -> io::Result<()> {
        queue!(out, MoveTo(0, 1))?;
        let mut used = 0usize;
        for (idx, label) in TAB_LABELS.iter().enumerate() {
            if idx > 0 {
                let sep = "  |  ";
                if used + sep.chars().count() >= width {
                    break;
                }
                queue!(out, SetForegroundColor(Color::DarkGrey), Print(sep))?;
                used += sep.chars().count();
            }
            let text = if idx == 0 {
                format!(" {label}")
            } else {
                (*label).to_owned()
            };
            let take = width.saturating_sub(used);
            if take == 0 {
                break;
            }
            let clipped = clip(&text, take);
            used += clipped.chars().count();
            if idx == self.tab.index() {
                queue!(
                    out,
                    SetForegroundColor(Color::Cyan),
                    SetAttribute(Attribute::Bold),
                    Print(clipped),
                    SetAttribute(Attribute::Reset)
                )?;
            } else {
                queue!(out, SetForegroundColor(Color::White), Print(clipped))?;
            }
        }
        queue!(out, ResetColor)?;
        Ok(())
    }

    fn draw_nav(
        &mut self,
        out: &mut impl Write,
        y: u16,
        width: usize,
        height: usize,
    ) -> io::Result<()> {
        let navbar_h = 3usize.min(height);
        let nav_focused = self.nav_focus == NavFocus::Navbar;
        let nav_title = if nav_focused {
            " Navbar · Tab scheme · Enter go · ↓ favourites "
        } else {
            " Navbar · Ctrl-L edit · Tab scheme "
        };
        let nav_border = if nav_focused {
            Color::Cyan
        } else {
            Color::DarkGrey
        };
        draw_box(out, 0, y, width, navbar_h, nav_title, "", nav_border, Color::Cyan)?;

        if navbar_h >= 2 && width >= 16 {
            let inner_w = width.saturating_sub(2);
            queue!(out, MoveTo(1, y + 1))?;
            let (badge_bg, badge_fg) = match self.scheme {
                Scheme::Https => (Color::Cyan, Color::Black),
                Scheme::Http => (Color::Yellow, Color::Black),
            };
            let badge = format!(" {} ", self.scheme.badge());
            queue!(
                out,
                Print(" "),
                SetBackgroundColor(badge_bg),
                SetForegroundColor(badge_fg),
                SetAttribute(Attribute::Bold),
                Print(&badge),
                SetAttribute(Attribute::Reset),
                SetForegroundColor(Color::DarkGrey),
                Print(" ://"),
                ResetColor
            )?;
            let prefix_used = 1 + badge.chars().count() + 4;
            let input_avail = inner_w.saturating_sub(prefix_used);
            let display = tail_clip(&self.input, input_avail);
            if self.input.is_empty() && !nav_focused {
                queue!(
                    out,
                    SetForegroundColor(Color::DarkGrey),
                    Print(clip("type host/path (scheme optional)...", input_avail)),
                    ResetColor
                )?;
            } else {
                queue!(
                    out,
                    SetForegroundColor(Color::White),
                    Print(display),
                    ResetColor
                )?;
            }
        }

        let fav_y = y + navbar_h as u16;
        let fav_h = height.saturating_sub(navbar_h);
        if fav_h == 0 {
            return Ok(());
        }
        let fav_focused = self.nav_focus == NavFocus::Favourites;
        let fav_border = if fav_focused {
            Color::Cyan
        } else {
            Color::DarkGrey
        };
        let fav_footer = format!(" {} bookmarks ", self.bookmarks.len());
        draw_box(
            out,
            0,
            fav_y,
            width,
            fav_h,
            " Favourites · ↑ / ↓ ",
            &fav_footer,
            fav_border,
            if fav_focused { Color::Cyan } else { Color::Grey },
        )?;

        let inner_h = fav_h.saturating_sub(2);
        let inner_w = width.saturating_sub(2);
        if inner_h == 0 || inner_w == 0 {
            return Ok(());
        }

        if self.bookmarks.is_empty() {
            queue!(
                out,
                MoveTo(2, fav_y + 1),
                SetForegroundColor(Color::DarkGrey),
                Print(clip("No favourites seeded from fav.json", inner_w.saturating_sub(1))),
                ResetColor
            )?;
            return Ok(());
        }

        let row_height = if inner_h >= 4 { 2 } else { 1 };
        let visible_items = (inner_h / row_height).max(1);
        if self.bookmark_selected < self.bookmark_scroll {
            self.bookmark_scroll = self.bookmark_selected;
        } else if self.bookmark_selected >= self.bookmark_scroll + visible_items {
            self.bookmark_scroll = self.bookmark_selected + 1 - visible_items;
        }

        let needs_scrollbar = self.bookmarks.len() > visible_items && inner_w >= 4;
        let text_w = if needs_scrollbar {
            inner_w.saturating_sub(1)
        } else {
            inner_w
        };

        for slot in 0..visible_items {
            let idx = self.bookmark_scroll + slot;
            if idx >= self.bookmarks.len() {
                break;
            }
            let bm = &self.bookmarks[idx];
            let selected = idx == self.bookmark_selected;
            let row_y = fav_y + 1 + (slot * row_height) as u16;
            let marker = if selected { "▸ " } else { "  " };

            let line1 = format!("{}{:02} {}", marker, idx + 1, bm.label);
            let line1_padded = pad_or_clip(&line1, text_w);
            queue!(out, MoveTo(1, row_y))?;
            if selected && fav_focused {
                queue!(
                    out,
                    SetBackgroundColor(Color::Cyan),
                    SetForegroundColor(Color::Black),
                    SetAttribute(Attribute::Bold),
                    Print(&line1_padded),
                    SetAttribute(Attribute::Reset)
                )?;
            } else if selected {
                queue!(
                    out,
                    SetBackgroundColor(Color::DarkGrey),
                    SetForegroundColor(Color::White),
                    Print(&line1_padded),
                    ResetColor
                )?;
            } else {
                queue!(
                    out,
                    SetForegroundColor(Color::White),
                    Print(&line1_padded),
                    ResetColor
                )?;
            }

            if row_height == 2 {
                let tag = if bm.url.starts_with("https://") {
                    "https"
                } else if bm.url.starts_with("http://") {
                    "http "
                } else {
                    "     "
                };
                let line2 = format!("     {tag}  {}", bm.url);
                let line2_padded = pad_or_clip(&line2, text_w);
                queue!(out, MoveTo(1, row_y + 1))?;
                if selected && fav_focused {
                    queue!(
                        out,
                        SetBackgroundColor(Color::Cyan),
                        SetForegroundColor(Color::Black),
                        Print(&line2_padded),
                        ResetColor
                    )?;
                } else if selected {
                    queue!(
                        out,
                        SetBackgroundColor(Color::DarkGrey),
                        SetForegroundColor(Color::Grey),
                        Print(&line2_padded),
                        ResetColor
                    )?;
                } else {
                    queue!(
                        out,
                        SetForegroundColor(Color::DarkGrey),
                        Print(&line2_padded),
                        ResetColor
                    )?;
                }
            }
        }

        if needs_scrollbar {
            draw_scrollbar(
                out,
                (width - 2) as u16,
                fav_y + 1,
                inner_h,
                self.bookmarks.len(),
                self.bookmark_scroll,
                visible_items,
            )?;
        }

        Ok(())
    }

    fn draw_scripts(
        &mut self,
        out: &mut impl Write,
        y: u16,
        width: usize,
        height: usize,
    ) -> io::Result<()> {
        let composer_h = 3usize.min(height);
        let list_h = height.saturating_sub(composer_h);
        if list_h > 0 {
            let footer = format!(" {} scripts ", self.scripts.len());
            draw_box(
                out,
                0,
                y,
                width,
                list_h,
                " Scripts · ↑ / ↓ · r run · p paste ",
                &footer,
                Color::Cyan,
                Color::Cyan,
            )?;
            let inner_h = list_h.saturating_sub(2);
            let inner_w = width.saturating_sub(2);
            if inner_h > 0 && inner_w > 0 {
                if self.scripts.is_empty() {
                    let msg = if self.page_url.is_empty() {
                        "No page loaded. Open a URL in tab 1 Nav to inspect page scripts."
                    } else {
                        "No script sources collected for this page."
                    };
                    queue!(
                        out,
                        MoveTo(2, y + 1),
                        SetForegroundColor(Color::DarkGrey),
                        Print(clip(msg, inner_w.saturating_sub(1))),
                        ResetColor
                    )?;
                } else {
                    let row_height = if inner_h >= 4 { 2 } else { 1 };
                    let visible_items = (inner_h / row_height).max(1);
                    if self.script_selected < self.script_scroll {
                        self.script_scroll = self.script_selected;
                    } else if self.script_selected >= self.script_scroll + visible_items {
                        self.script_scroll = self.script_selected + 1 - visible_items;
                    }
                    let needs_scrollbar = self.scripts.len() > visible_items && inner_w >= 4;
                    let text_w = if needs_scrollbar {
                        inner_w.saturating_sub(1)
                    } else {
                        inner_w
                    };

                    for slot in 0..visible_items {
                        let idx = self.script_scroll + slot;
                        if idx >= self.scripts.len() {
                            break;
                        }
                        let s = &self.scripts[idx];
                        let selected = idx == self.script_selected;
                        let row_y = y + 1 + (slot * row_height) as u16;
                        let marker = if selected { "▸ " } else { "  " };
                        let source_kind = match s.inline_bytes {
                            Some(bytes) => format!("inline {bytes}B"),
                            None => "external loader-owned".to_owned(),
                        };
                        let line1 = format!(
                            "{}{:02} {}  ·  {}  ·  nodes={}",
                            marker,
                            idx + 1,
                            source_kind,
                            s.kind,
                            s.node_count
                        );
                        let line1_padded = pad_or_clip(&line1, text_w);
                        queue!(out, MoveTo(1, row_y))?;
                        if selected {
                            queue!(
                                out,
                                SetBackgroundColor(Color::Cyan),
                                SetForegroundColor(Color::Black),
                                SetAttribute(Attribute::Bold),
                                Print(&line1_padded),
                                SetAttribute(Attribute::Reset)
                            )?;
                        } else {
                            queue!(
                                out,
                                SetForegroundColor(Color::White),
                                Print(&line1_padded),
                                ResetColor
                            )?;
                        }
                        if row_height == 2 {
                            let line2 = format!("     {}", s.origin);
                            let line2_padded = pad_or_clip(&line2, text_w);
                            queue!(out, MoveTo(1, row_y + 1))?;
                            if selected {
                                queue!(
                                    out,
                                    SetBackgroundColor(Color::Cyan),
                                    SetForegroundColor(Color::Black),
                                    Print(&line2_padded),
                                    ResetColor
                                )?;
                            } else {
                                queue!(
                                    out,
                                    SetForegroundColor(Color::DarkGrey),
                                    Print(&line2_padded),
                                    ResetColor
                                )?;
                            }
                        }
                    }

                    if needs_scrollbar {
                        draw_scrollbar(
                            out,
                            (width - 2) as u16,
                            y + 1,
                            inner_h,
                            self.scripts.len(),
                            self.script_scroll,
                            visible_items,
                        )?;
                    }
                }
            }
        }

        if composer_h > 0 {
            let composer_y = y + list_h as u16;
            let (title, border) = if let Some(script) = &self.script {
                (
                    format!(
                        " Script paste · {} / {} B · :end runs · :cancel discards ",
                        script.len() + self.input.len(),
                        shellio::MAX_SCRIPT_BYTES
                    ),
                    Color::Yellow,
                )
            } else {
                (" Script actions ".to_owned(), Color::DarkGrey)
            };
            draw_box(out, 0, composer_y, width, composer_h, &title, "", border, border)?;
            if composer_h >= 2 && width >= 4 {
                let inner_w = width.saturating_sub(2);
                queue!(out, MoveTo(1, composer_y + 1))?;
                if self.script.is_some() {
                    let prefix = "js> ";
                    let avail = inner_w.saturating_sub(prefix.len());
                    queue!(
                        out,
                        SetForegroundColor(Color::Yellow),
                        Print(prefix),
                        SetForegroundColor(Color::White),
                        Print(tail_clip(&self.input, avail)),
                        ResetColor
                    )?;
                } else {
                    queue!(
                        out,
                        SetForegroundColor(Color::Grey),
                        Print(clip(
                            " Press r to run page scripts  ·  p to paste custom JS  ·  l to refresh list",
                            inner_w
                        )),
                        ResetColor
                    )?;
                }
            }
        }
        Ok(())
    }

    fn draw_logs(
        &mut self,
        out: &mut impl Write,
        y: u16,
        width: usize,
        height: usize,
    ) -> io::Result<()> {
        let footer = format!(
            " {} lines · {} ",
            self.history.len(),
            if self.log_follow { "FOLLOW" } else { "PAUSED" }
        );
        draw_box(
            out,
            0,
            y,
            width,
            height,
            " Logs · ↑ / ↓ · PgUp/PgDn · Home/End ",
            &footer,
            Color::Cyan,
            Color::Cyan,
        )?;

        let inner_h = height.saturating_sub(2);
        let inner_w = width.saturating_sub(2);
        if inner_h == 0 || inner_w == 0 {
            return Ok(());
        }

        if self.history.is_empty() {
            queue!(
                out,
                MoveTo(2, y + 1),
                SetForegroundColor(Color::DarkGrey),
                Print(clip("No log lines yet.", inner_w.saturating_sub(1))),
                ResetColor
            )?;
            return Ok(());
        }

        let total = self.history.len();
        let max_start = total.saturating_sub(inner_h);
        let start = if self.log_follow {
            self.log_scroll = total.saturating_sub(1);
            max_start
        } else {
            self.log_scroll.min(max_start)
        };
        let needs_scrollbar = total > inner_h && inner_w >= 4;
        let text_w = if needs_scrollbar {
            inner_w.saturating_sub(1)
        } else {
            inner_w
        };

        for row in 0..inner_h {
            let idx = start + row;
            if idx >= total {
                break;
            }
            let line = &self.history[idx];
            let lower = line.to_ascii_lowercase();
            let color = if lower.contains("failed")
                || lower.contains("error")
                || lower.contains("rejected")
                || lower.contains("exceeds")
                || lower.contains("too long")
            {
                Color::Red
            } else if lower.contains("wait for the page")
                || lower.contains("no page is loaded")
                || lower.contains("enter an https")
            {
                Color::Yellow
            } else if lower.contains("published=") {
                Color::Green
            } else if line.starts_with("surf: ") {
                Color::Cyan
            } else {
                Color::White
            };
            queue!(
                out,
                MoveTo(1, y + 1 + row as u16),
                SetForegroundColor(color),
                Print(clip(line, text_w)),
                ResetColor
            )?;
        }

        if needs_scrollbar {
            draw_scrollbar(
                out,
                (width - 2) as u16,
                y + 1,
                inner_h,
                total,
                start,
                inner_h,
            )?;
        }
        Ok(())
    }

    fn draw_footer(
        &self,
        out: &mut impl Write,
        y: u16,
        width: usize,
        rows: usize,
    ) -> io::Result<()> {
        let hints = match self.tab {
            Tab::Nav if self.nav_focus == NavFocus::Navbar => {
                "Alt-1/2/3 tab  Tab https/http  Enter open  ↓ favourites  Ctrl-U clear  Esc shell  Ctrl-Q exit"
            }
            Tab::Nav => {
                "1/2/3 tab  ↑/↓ select  Enter open  s https/http  Ctrl-L navbar  Esc shell  Ctrl-Q exit"
            }
            Tab::Scripts if self.script.is_some() => {
                "Enter newline  :end run script  :cancel discard  Ctrl-C cancel  Esc shell  Ctrl-Q exit"
            }
            Tab::Scripts => {
                "1/2/3 tab  ↑/↓ select  r run  p paste  l refresh  Esc shell  Ctrl-Q exit"
            }
            Tab::Logs => {
                "1/2/3 tab  ↑/↓ scroll  PgUp/PgDn page  Home/End tail  c clear  Esc shell  Ctrl-Q exit"
            }
        };

        if rows >= 2 {
            queue!(out, MoveTo(0, y))?;
            if let Some((status, is_err)) = &self.status_line {
                let color = if *is_err { Color::Yellow } else { Color::Green };
                queue!(
                    out,
                    SetForegroundColor(color),
                    Print(clip(status, width)),
                    ResetColor
                )?;
            } else {
                queue!(
                    out,
                    SetForegroundColor(Color::Cyan),
                    Print(clip("F1 Nav  F2 Scripts  F3 Logs  F4 toggle scheme", width)),
                    ResetColor
                )?;
            }
            queue!(
                out,
                MoveTo(0, y + 1),
                SetForegroundColor(Color::Cyan),
                Print(clip(hints, width)),
                ResetColor
            )?;
        } else {
            queue!(
                out,
                MoveTo(0, y),
                SetForegroundColor(Color::Cyan),
                Print(clip(hints, width)),
                ResetColor
            )?;
        }
        Ok(())
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        let _ = self.restore();
        if let Some(lease) = self.lease.take() {
            let _ = lease.release_to_shell();
        }
    }
}

fn draw_box(
    out: &mut impl Write,
    x: u16,
    y: u16,
    width: usize,
    height: usize,
    title: &str,
    bottom_label: &str,
    border_color: Color,
    title_color: Color,
) -> io::Result<()> {
    if width < 2 || height < 2 {
        return Ok(());
    }
    let inner_w = width - 2;
    let clipped_title = clip(title, inner_w);
    let title_len = clipped_title.chars().count();
    let rem_top = inner_w.saturating_sub(title_len);
    queue!(
        out,
        MoveTo(x, y),
        SetForegroundColor(border_color),
        Print("┌"),
        SetForegroundColor(title_color),
        Print(&clipped_title),
        SetForegroundColor(border_color),
        Print("─".repeat(rem_top)),
        Print("┐")
    )?;
    for row in 1..height - 1 {
        let ry = y + row as u16;
        queue!(
            out,
            MoveTo(x, ry),
            SetForegroundColor(border_color),
            Print("│"),
            MoveTo(x + (width - 1) as u16, ry),
            Print("│")
        )?;
    }
    let clipped_bottom = clip(bottom_label, inner_w);
    let bottom_len = clipped_bottom.chars().count();
    let rem_bottom = inner_w.saturating_sub(bottom_len);
    queue!(
        out,
        MoveTo(x, y + (height - 1) as u16),
        SetForegroundColor(border_color),
        Print("└"),
        SetForegroundColor(Color::DarkGrey),
        Print(&clipped_bottom),
        SetForegroundColor(border_color),
        Print("─".repeat(rem_bottom)),
        Print("┘"),
        ResetColor
    )?;
    Ok(())
}

fn draw_scrollbar(
    out: &mut impl Write,
    x: u16,
    y: u16,
    height: usize,
    total: usize,
    offset: usize,
    visible: usize,
) -> io::Result<()> {
    if height < 3 || total <= visible {
        return Ok(());
    }
    queue!(
        out,
        MoveTo(x, y),
        SetForegroundColor(Color::Grey),
        Print("▲")
    )?;
    let track_h = height - 2;
    let thumb_h = ((visible * track_h) / total).max(1).min(track_h);
    let max_offset = total.saturating_sub(visible);
    let thumb_pos = if max_offset == 0 {
        0
    } else {
        (offset.min(max_offset) * (track_h - thumb_h)) / max_offset
    };
    for i in 0..track_h {
        let ch = if i >= thumb_pos && i < thumb_pos + thumb_h {
            "█"
        } else {
            "│"
        };
        let color = if i >= thumb_pos && i < thumb_pos + thumb_h {
            Color::Grey
        } else {
            Color::DarkGrey
        };
        queue!(
            out,
            MoveTo(x, y + 1 + i as u16),
            SetForegroundColor(color),
            Print(ch)
        )?;
    }
    queue!(
        out,
        MoveTo(x, y + (height - 1) as u16),
        SetForegroundColor(Color::Grey),
        Print("▼"),
        ResetColor
    )?;
    Ok(())
}

fn clip(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn tail_clip(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        text.to_owned()
    } else {
        chars[chars.len() - max_chars..].iter().collect()
    }
}

fn pad_or_clip(text: &str, width: usize) -> String {
    let mut out = String::with_capacity(width);
    let mut count = 0usize;
    for ch in text.chars() {
        if count == width {
            break;
        }
        out.push(ch);
        count += 1;
    }
    while count < width {
        out.push(' ');
        count += 1;
    }
    out
}

fn lease_error(error: vshell::TerminalLeaseError) -> io::Error {
    use vshell::TerminalLeaseError;
    let message = match error {
        TerminalLeaseError::Unsupported => "terminal handoff is unsupported",
        TerminalLeaseError::NotActive => "terminal lease is not active",
        TerminalLeaseError::Stale => "terminal lease epoch is stale",
        TerminalLeaseError::Detached => "terminal console is detached",
        TerminalLeaseError::Busy => "terminal ownership could not be transferred",
        TerminalLeaseError::Transport(code) => {
            crate::logging::log(
                trueos::logl::level::ERROR,
                format_args!("surf: terminal lease transport error {code}"),
            );
            "terminal lease transport error"
        }
    };
    io::Error::new(io::ErrorKind::Other, message)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_frame(status: &str, color: Color) -> Vec<u8> {
        let mut bytes = Vec::new();
        queue!(
            bytes,
            Hide,
            ResetColor,
            MoveTo(0, 0),
            Clear(ClearType::All),
            MoveTo(0, 0),
            SetForegroundColor(Color::Cyan),
            Print("SURF"),
            ResetColor,
            MoveTo(0, 3),
            Print("constant body"),
            MoveTo(0, 5),
            SetForegroundColor(color),
            Print(status),
            ResetColor,
            Hide
        )
        .unwrap();
        bytes
    }

    #[test]
    fn status_change_paints_only_changed_cells_without_clearing_the_frame() {
        crossterm::style::force_color_output(true);
        let first = Screen::from_ansi(16, 6, &sample_frame("ready", Color::Green)).unwrap();
        let second = Screen::from_ansi(16, 6, &sample_frame("failed", Color::Yellow)).unwrap();
        let mut diff = Vec::new();
        paint_screen_diff(Some(&first), &second, &mut diff).unwrap();

        assert!(!diff.windows(4).any(|bytes| bytes == b"\x1b[2J"));
        assert!(!String::from_utf8_lossy(&diff).contains("constant body"));
        assert!(diff.windows(6).any(|bytes| bytes == b"\x1b[6;1H"));

        let mut replay = first;
        replay.apply_ansi(&diff).unwrap();
        assert_eq!(replay.cells, second.cells);

        let mut unchanged = Vec::new();
        paint_screen_diff(Some(&second), &second, &mut unchanged).unwrap();
        assert!(unchanged.is_empty());
    }

    #[test]
    fn hidden_frame_diagnostics_do_not_dirty_the_console() {
        let mut console = Console::new(None);
        console.dirty = false;
        console.receive_output("surf: f=1 attempts=1 published=0 busy=0 reason=image".into());
        assert_eq!(console.history.len(), 1);
        assert!(!console.dirty);

        console.tab = Tab::Logs;
        console.receive_output("surf: published=1 f=1".into());
        assert!(console.dirty);

        console.tab = Tab::Nav;
        console.dirty = false;
        let status = "surf: downloading https://example.com/";
        console.receive_output(status.into());
        assert!(console.dirty);
        assert_eq!(console.status_line.as_ref().map(|(text, _)| text.as_str()), Some(status));

        console.dirty = false;
        console.receive_output(status.into());
        assert!(!console.dirty, "an unchanged status must not repaint");
    }

    #[test]
    fn seeds_bookmarks_from_embedded_fav_json() {
        let bookmarks = seed_bookmarks();
        assert!(!bookmarks.is_empty());
        assert!(bookmarks.iter().any(|b| b.url == "https://example.com/"));
        assert!(bookmarks.iter().any(|b| b.url == "http://192.168.178.94:1011/"));
        assert!(bookmarks.iter().all(|b| !b.label.is_empty() && !b.url.is_empty()));
    }

    #[test]
    fn resolve_nav_url_prepends_selected_scheme_when_omitted() {
        assert_eq!(
            resolve_nav_url("example.com/path", Scheme::Https),
            "https://example.com/path"
        );
        assert_eq!(
            resolve_nav_url("192.168.178.94:8338/", Scheme::Http),
            "http://192.168.178.94:8338/"
        );
        assert_eq!(
            resolve_nav_url("  https://example.org/a ", Scheme::Http),
            "https://example.org/a"
        );
        assert_eq!(
            resolve_nav_url("http://127.0.0.1:8080/", Scheme::Https),
            "http://127.0.0.1:8080/"
        );
    }

    #[test]
    fn scheme_toggle_and_strip_work() {
        assert_eq!(Scheme::Https.toggle(), Scheme::Http);
        assert_eq!(Scheme::Http.toggle(), Scheme::Https);
        assert_eq!(strip_scheme("https://example.com/"), "example.com/");
        assert_eq!(strip_scheme("http://localhost"), "localhost");
        assert_eq!(strip_scheme("example.com"), "example.com");
    }
}
