//! Integrated terminal for RustCraft.
//!
//! [`TerminalSession`] spawns a shell in a pseudo terminal (ConPTY on Windows,
//! forkpty elsewhere) through `portable-pty`, parses its output with a VT100
//! emulator and exposes cheap snapshots of the visible screen. The UI renders
//! the snapshots as positioned text runs and forwards key input.

use std::{
    io::{Read, Write},
    num::NonZeroU16,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
};

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, SlavePty, native_pty_system};
use vt100::Parser;

/// Default number of scrollback lines kept in the emulator.
pub const DEFAULT_SCROLLBACK: usize = 1000;

fn nz(value: u16) -> NonZeroU16 {
    NonZeroU16::new(value.max(1)).expect("value is at least 1")
}

/// Errors from terminal operations.
#[derive(Debug, thiserror::Error)]
pub enum TerminalError {
    #[error("cannot start terminal: {0}")]
    Spawn(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("terminal is not running")]
    NotRunning,
}

/// A color of one terminal cell.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TerminalColor {
    #[default]
    Default,
    Indexed(u8),
    Rgb(u8, u8, u8),
}

/// A horizontal run of cells sharing one style.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TerminalRun {
    /// 0-based starting column.
    pub column: usize,
    /// Number of cells covered.
    pub columns: usize,
    pub text: String,
    pub foreground: TerminalColor,
    pub background: TerminalColor,
    pub bold: bool,
}

/// One screen line.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalLine {
    pub runs: Vec<TerminalRun>,
}

/// Immutable view of the visible screen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TerminalSnapshot {
    pub rows: usize,
    pub cols: usize,
    pub cursor_row: usize,
    pub cursor_col: usize,
    pub cursor_visible: bool,
    pub lines: Vec<TerminalLine>,
    /// Monotonic screen version; changes whenever output was parsed.
    pub generation: u64,
}

fn convert_color(color: vt100::Color) -> TerminalColor {
    match color {
        vt100::Color::Default => TerminalColor::Default,
        vt100::Color::Idx(index) => TerminalColor::Indexed(index),
        vt100::Color::Rgb(r, g, b) => TerminalColor::Rgb(r, g, b),
    }
}

/// Convert an emulator screen into renderable runs.
///
/// Blank default cells are skipped, runs are merged by style.
pub fn screen_to_lines(screen: &vt100::Screen) -> Vec<TerminalLine> {
    let (rows, cols) = screen.size();
    let rows = rows.get();
    let cols = cols.get();
    let mut lines = Vec::with_capacity(rows as usize);

    for row in 0..rows {
        let mut line = TerminalLine::default();
        let mut current: Option<TerminalRun> = None;

        for col in 0..cols {
            let Some(cell) = screen.cell(row, col) else {
                continue;
            };
            let contents = cell.contents();
            let foreground = convert_color(cell.fgcolor());
            let background = convert_color(cell.bgcolor());
            let bold = cell.bold();

            // Skip plain blanks to keep the element count low.
            if contents == " "
                && background == TerminalColor::Default
                && foreground == TerminalColor::Default
            {
                if let Some(run) = current.take() {
                    line.runs.push(run);
                }
                continue;
            }

            match &mut current {
                Some(run)
                    if run.foreground == foreground
                        && run.background == background
                        && run.bold == bold =>
                {
                    run.text.push_str(&contents);
                    run.columns += 1;
                }
                _ => {
                    if let Some(run) = current.take() {
                        line.runs.push(run);
                    }
                    current = Some(TerminalRun {
                        column: col as usize,
                        columns: 1,
                        text: contents.to_string(),
                        foreground,
                        background,
                        bold,
                    });
                }
            }
        }
        if let Some(run) = current {
            line.runs.push(run);
        }
        lines.push(line);
    }
    lines
}

/// A running shell attached to a pty.
pub struct TerminalSession {
    parser: Arc<Mutex<Parser>>,
    writer: Arc<Mutex<Box<dyn Write + Send>>>,
    master: Box<dyn MasterPty + Send>,
    /// Kept alive on purpose: some platforms misbehave when the slave handle
    /// closes before the child exits.
    _slave: Box<dyn SlavePty + Send>,
    child: Box<dyn Child + Send + Sync>,
    generation: Arc<AtomicU64>,
    reader: Option<thread::JoinHandle<()>>,
}

impl TerminalSession {
    /// Spawn `shell` (or the platform default) in `cwd` with the given size.
    pub fn spawn(cwd: &std::path::Path, cols: u16, rows: u16) -> Result<Self, TerminalError> {
        Self::spawn_shell(cwd, cols, rows, None)
    }

    /// Spawn a specific shell executable (default: PowerShell / $SHELL).
    pub fn spawn_shell(
        cwd: &std::path::Path,
        cols: u16,
        rows: u16,
        shell: Option<&str>,
    ) -> Result<Self, TerminalError> {
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| TerminalError::Spawn(err.to_string()))?;

        let mut command = match shell {
            Some(shell) => CommandBuilder::new(shell),
            None if cfg!(windows) => CommandBuilder::new("powershell.exe"),
            None => {
                let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into());
                CommandBuilder::new(shell)
            }
        };
        command.cwd(cwd);
        command.env("TERM", "xterm-256color");

        let child = pair
            .slave
            .spawn_command(command)
            .map_err(|err| TerminalError::Spawn(err.to_string()))?;

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|err| TerminalError::Spawn(err.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|err| TerminalError::Spawn(err.to_string()))?;

        let writer = Arc::new(Mutex::new(writer));
        let reader_writer = writer.clone();

        let parser = Arc::new(Mutex::new(Parser::new(
            nz(rows),
            nz(cols),
            DEFAULT_SCROLLBACK,
        )));
        let generation = Arc::new(AtomicU64::new(0));

        let reader_parser = parser.clone();
        let reader_generation = generation.clone();
        let reader_thread = thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            loop {
                match reader.read(&mut buffer) {
                    Ok(0) => {
                        eprintln!("terminal reader: end of stream");
                        break;
                    }
                    Err(err) => {
                        eprintln!("terminal reader error: {err}");
                        break;
                    }
                    Ok(read) => {
                        let chunk = &buffer[..read];
                        let mut replies: Vec<String> = Vec::new();
                        if let Ok(mut parser) = reader_parser.lock() {
                            parser.process(chunk);
                            // Answer terminal queries. PowerShell (and other
                            // shells) ask for the cursor position with
                            // ESC[6n at startup and block until the terminal
                            // replies ESC[{row};{col}R.
                            if chunk.windows(4).any(|w| w == b"\x1b[6n") {
                                let (row, col) = parser.screen().cursor_position();
                                replies.push(format!("\x1b[{};{}R", row + 1, col + 1));
                            }
                            // Primary device attributes (ESC[c / ESC[0c).
                            if chunk.windows(3).any(|w| w == b"\x1bc")
                                || chunk.windows(4).any(|w| w == b"\x1b[0c")
                            {
                                replies.push("\x1b[?65;1;9c".to_string());
                            }
                        }
                        if !replies.is_empty() {
                            if let Ok(mut writer) = reader_writer.lock() {
                                for reply in replies {
                                    let _ = writer.write_all(reply.as_bytes());
                                }
                                let _ = writer.flush();
                            }
                        }
                        reader_generation.fetch_add(1, Ordering::SeqCst);
                    }
                }
            }
        });

        Ok(Self {
            parser,
            writer,
            master: pair.master,
            _slave: pair.slave,
            child,
            generation,
            reader: Some(reader_thread),
        })
    }

    /// Send bytes (keystrokes) to the shell.
    pub fn write(&self, data: &[u8]) -> Result<(), TerminalError> {
        let mut writer = self.writer.lock().map_err(|_| TerminalError::NotRunning)?;
        writer.write_all(data)?;
        writer.flush()?;
        Ok(())
    }

    /// Resize the pty and the emulator.
    pub fn resize(&self, cols: u16, rows: u16) -> Result<(), TerminalError> {
        if cols == 0 || rows == 0 {
            return Ok(());
        }
        self.master
            .resize(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| TerminalError::Spawn(err.to_string()))?;
        if let Ok(mut parser) = self.parser.lock() {
            parser.set_size(nz(rows), nz(cols));
        }
        self.generation.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    /// Current screen version (changes on every parsed output chunk).
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    /// Copy the visible screen.
    pub fn snapshot(&self) -> TerminalSnapshot {
        let generation = self.generation();
        let Ok(parser) = self.parser.lock() else {
            return TerminalSnapshot {
                generation,
                ..TerminalSnapshot::default()
            };
        };
        let screen = parser.screen();
        let (rows, cols) = screen.size();
        let (cursor_row, cursor_col) = screen.cursor_position();
        TerminalSnapshot {
            rows: rows.get() as usize,
            cols: cols.get() as usize,
            cursor_row: cursor_row as usize,
            cursor_col: cursor_col as usize,
            cursor_visible: !screen.hide_cursor(),
            lines: screen_to_lines(screen),
            generation,
        }
    }

    /// Whether the shell process is still alive.
    pub fn is_running(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for TerminalSession {
    fn drop(&mut self) {
        let _ = self.child.kill();
        // The reader thread unblocks when the pty is closed with this
        // session; joining it here could hang forever, so detach it.
        self.reader.take();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(input: &str) -> TerminalSnapshot {
        let mut parser = Parser::new(nz(4), nz(20), 0);
        parser.process(input.as_bytes());
        let screen = parser.screen();
        let (rows, cols) = screen.size();
        TerminalSnapshot {
            rows: rows.get() as usize,
            cols: cols.get() as usize,
            cursor_row: screen.cursor_position().0 as usize,
            cursor_col: screen.cursor_position().1 as usize,
            cursor_visible: !screen.hide_cursor(),
            lines: screen_to_lines(screen),
            generation: 1,
        }
    }

    #[test]
    fn renders_plain_text() {
        let snapshot = parse("hello");
        assert_eq!(snapshot.lines[0].runs[0].text, "hello");
        assert_eq!(snapshot.lines[0].runs[0].column, 0);
        assert_eq!(snapshot.cursor_col, 5);
    }

    #[test]
    fn renders_colors_and_merges_runs() {
        let snapshot = parse("\x1b[31mred\x1b[0m plain");
        let runs = &snapshot.lines[0].runs;
        assert_eq!(runs[0].text, "red");
        assert_eq!(runs[0].foreground, TerminalColor::Indexed(1));
        assert!(runs.iter().any(|run| run.text.contains("plain")));
    }

    #[test]
    fn handles_newlines_and_cursor_movement() {
        let snapshot = parse("one\r\ntwo\r\nthree");
        assert_eq!(snapshot.lines[0].runs[0].text, "one");
        assert_eq!(snapshot.lines[1].runs[0].text, "two");
        assert_eq!(snapshot.cursor_row, 2);
    }

    #[test]
    fn background_colors_cover_blank_cells() {
        let snapshot = parse("\x1b[44m   \x1b[0m");
        let run = &snapshot.lines[0].runs[0];
        assert_eq!(run.columns, 3);
        assert_eq!(run.background, TerminalColor::Indexed(4));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "spawns a real shell through ConPTY/pty"]
    fn spawns_a_shell_and_shows_output() {
        let dir = std::env::temp_dir();
        let mut session = TerminalSession::spawn(&dir, 80, 24).expect("spawn shell");
        std::thread::sleep(std::time::Duration::from_millis(1000));
        eprintln!("shell running after 1s: {}", session.is_running());
        session.write(b"echo rustcraft-terminal-ok\r").unwrap();

        let mut seen = false;
        let mut last_text = String::new();
        for attempt in 0..200 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let snapshot = session.snapshot();
            let text: String = snapshot
                .lines
                .iter()
                .flat_map(|line| line.runs.iter().map(|run| run.text.as_str()))
                .collect();
            if attempt % 20 == 0 {
                eprintln!("attempt {attempt}: {text:?}");
            }
            last_text = text;
            if last_text.contains("rustcraft-terminal-ok") {
                seen = true;
                break;
            }
        }
        assert!(seen, "shell output not observed; screen was: {last_text:?}");
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "spawns cmd.exe through ConPTY/pty"]
    fn cmd_exe_produces_output() {
        let dir = std::env::temp_dir();
        let session = TerminalSession::spawn_shell(&dir, 80, 24, Some("cmd.exe")).expect("spawn cmd");
        session.write(b"echo rustcraft-terminal-ok\r").unwrap();

        let mut seen = false;
        for _ in 0..100 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            let snapshot = session.snapshot();
            let text: String = snapshot
                .lines
                .iter()
                .flat_map(|line| line.runs.iter().map(|run| run.text.as_str()))
                .collect();
            if text.contains("rustcraft-terminal-ok") {
                seen = true;
                break;
            }
        }
        assert!(seen, "cmd.exe output not observed");
    }
}
