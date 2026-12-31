//! UI state and key handling.

use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::Duration;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::TableState;

use crate::process::{self, Row, Snapshot, Sort, View};

const REFRESH: Duration = Duration::from_secs(2);
const PAGE: isize = 10;

pub struct Confirm {
    pub key: String,
    pub name: String,
    pub count: usize,
}

pub struct App {
    pub snapshot: Snapshot,
    pub loaded: bool,
    pub view: View,
    pub sort: Sort,
    pub filter: String,
    pub filtering: bool,
    pub rows: Vec<Row>,
    pub table: TableState,
    pub confirm: Option<Confirm>,
    /// Outcome of the last action, and whether it was an error.
    pub status: Option<(String, bool)>,
    pub should_quit: bool,
    snapshots: Receiver<Snapshot>,
    refresh: Sender<()>,
}

impl App {
    pub fn new() -> Self {
        // Collect in the background so a slow `lsof` never freezes the UI.
        let (snapshot_tx, snapshots) = mpsc::channel();
        let (refresh, refresh_rx) = mpsc::channel();
        thread::spawn(move || {
            while snapshot_tx.send(process::collect()).is_ok() {
                if refresh_rx.recv_timeout(REFRESH) == Err(RecvTimeoutError::Disconnected) {
                    break;
                }
            }
        });

        App {
            snapshot: Snapshot::default(),
            loaded: false,
            view: View::Apps,
            sort: Sort::Memory,
            filter: String::new(),
            filtering: false,
            rows: Vec::new(),
            table: TableState::default(),
            confirm: None,
            status: None,
            should_quit: false,
            snapshots,
            refresh,
        }
    }

    pub fn poll(&mut self) {
        if let Some(snapshot) = self.snapshots.try_iter().last() {
            self.snapshot = snapshot;
            self.loaded = true;
            self.rebuild();
        }
    }

    /// Recomputes rows, keeping the same item selected even if it moved.
    fn rebuild(&mut self) {
        let selected_key = self.selected().map(|row| row.key.clone());
        let previous = self.table.selected().unwrap_or(0);
        self.rows = process::rows(&self.snapshot, self.view, self.sort, &self.filter);
        let index = selected_key
            .and_then(|key| self.rows.iter().position(|row| row.key == key))
            .unwrap_or(previous)
            .min(self.rows.len().saturating_sub(1));
        self.table.select((!self.rows.is_empty()).then_some(index));
    }

    /// Recomputes rows and jumps to the top, for a new view, sort or filter.
    fn reset(&mut self) {
        self.table = TableState::default();
        self.rows.clear();
        self.rebuild();
    }

    pub fn selected(&self) -> Option<&Row> {
        self.rows.get(self.table.selected()?)
    }

    fn move_by(&mut self, delta: isize) {
        if self.rows.is_empty() {
            return;
        }
        let last = self.rows.len() as isize - 1;
        let current = self.table.selected().unwrap_or(0) as isize;
        self.table
            .select(Some((current + delta).clamp(0, last) as usize));
    }

    fn set_view(&mut self, view: View) {
        self.view = view;
        self.reset();
    }

    fn cycle_view(&mut self, step: usize) {
        let index = View::ALL.iter().position(|v| *v == self.view).unwrap_or(0);
        self.set_view(View::ALL[(index + step) % View::ALL.len()]);
    }

    fn ask_to_kill(&mut self) {
        let Some(row) = self.selected() else { return };
        match process::kill_targets(&row.pids, &self.snapshot.processes, std::process::id()) {
            Ok(targets) => {
                self.confirm = Some(Confirm {
                    key: row.key.clone(),
                    name: row.name.clone(),
                    count: targets.len(),
                });
            }
            Err(error) => {
                self.status = Some((format!("Cannot kill {}: {error}", row.name), true));
            }
        }
    }

    fn kill(&mut self, force: bool) {
        let Some(confirm) = self.confirm.take() else { return };
        // Resolve PIDs again: the list may have refreshed while the dialog was open.
        let result = self
            .rows
            .iter()
            .find(|row| row.key == confirm.key)
            .ok_or_else(|| "it has already exited".to_string())
            .and_then(|row| {
                process::kill_targets(&row.pids, &self.snapshot.processes, std::process::id())
            })
            .and_then(|targets| process::signal(&targets, force));

        self.status = Some(match result {
            Ok(count) => {
                let verb = if force { "Force killed" } else { "Asked to quit" };
                let noun = if count == 1 { "process" } else { "processes" };
                (format!("{verb} {} ({count} {noun})", confirm.name), false)
            }
            Err(error) => (format!("{}: {error}", confirm.name), true),
        });
        let _ = self.refresh.send(());
    }

    pub fn on_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.should_quit = true;
            return;
        }
        if self.confirm.is_some() {
            match key.code {
                KeyCode::Char('y') | KeyCode::Enter => self.kill(false),
                KeyCode::Char('f') => self.kill(true),
                KeyCode::Char('n') | KeyCode::Char('q') | KeyCode::Esc => self.confirm = None,
                _ => {}
            }
            return;
        }
        if self.filtering {
            match key.code {
                KeyCode::Enter => self.filtering = false,
                KeyCode::Esc => {
                    self.filtering = false;
                    self.filter.clear();
                    self.reset();
                }
                KeyCode::Backspace => {
                    self.filter.pop();
                    self.reset();
                }
                KeyCode::Char(c) => {
                    self.filter.push(c);
                    self.reset();
                }
                KeyCode::Up => self.move_by(-1),
                KeyCode::Down => self.move_by(1),
                _ => {}
            }
            return;
        }

        self.status = None;
        match key.code {
            KeyCode::Char('q') => self.should_quit = true,
            KeyCode::Esc if !self.filter.is_empty() => {
                self.filter.clear();
                self.reset();
            }
            KeyCode::Esc => self.should_quit = true,
            KeyCode::Up | KeyCode::Char('k') => self.move_by(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_by(1),
            KeyCode::PageUp => self.move_by(-PAGE),
            KeyCode::PageDown => self.move_by(PAGE),
            KeyCode::Home | KeyCode::Char('g') => self.move_by(-(self.rows.len() as isize)),
            KeyCode::End | KeyCode::Char('G') => self.move_by(self.rows.len() as isize),
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => self.cycle_view(1),
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => {
                self.cycle_view(View::ALL.len() - 1)
            }
            KeyCode::Char('1') => self.set_view(View::Apps),
            KeyCode::Char('2') => self.set_view(View::Ports),
            KeyCode::Char('3') => self.set_view(View::All),
            KeyCode::Char('s') => {
                self.sort = self.sort.next();
                self.reset();
            }
            KeyCode::Char('/') => self.filtering = true,
            KeyCode::Char('r') => {
                let _ = self.refresh.send(());
            }
            KeyCode::Enter | KeyCode::Char('d') => self.ask_to_kill(),
            _ => {}
        }
    }
}
