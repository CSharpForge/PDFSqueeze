//! Connects the window to the engine. One PDF is shrunk at a time, on a thread of its own.

use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::{self, JoinHandle};

use anyhow::Result;
use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::ui::{MainWindow, Row, State};
use crate::{Control, Error, Level, output, readable_size, squeeze};

thread_local! {
    /// The app, reachable from work that other threads send to the UI thread.
    static APP: RefCell<Option<Rc<App>>> = const { RefCell::new(None) };
}

pub struct App {
    pub window: MainWindow,
    rows: Rc<VecModel<Row>>,
    /// The file behind each row.
    files: RefCell<Vec<PathBuf>>,
    cancel: Arc<AtomicBool>,
    worker: RefCell<Option<JoinHandle<()>>>,
    totals: Cell<Totals>,
}

/// What happened to the files in the list so far. Carrying on after a cancel keeps counting.
#[derive(Clone, Copy, Default)]
struct Totals {
    finished: usize,
    shrunk: usize,
    unchanged: usize,
    failed: usize,
    saved: usize,
}

enum Outcome {
    Shrunk { before: usize, after: usize, repaired: bool },
    Unchanged,
    Failed(String),
    Cancelled,
}

/// Opens the window, with any files given on the command line already in the list.
pub fn run() -> Result<()> {
    let app = App::new()?;
    for path in std::env::args_os().skip(1) {
        app.add(path.into());
    }
    app.window.run()?;
    app.finish();
    Ok(())
}

fn on_ui(action: impl FnOnce(&Rc<App>) + Send + 'static) {
    // Fails only while the app is closing, when there's nothing to update.
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(app) = APP.with_borrow(Clone::clone) {
            action(&app);
        }
    });
}

impl App {
    pub fn new() -> Result<Rc<App>> {
        slint::BackendSelector::new().backend_name("winit".into()).select()?;
        let app = Rc::new(App {
            window: MainWindow::new()?,
            rows: Rc::default(),
            files: RefCell::default(),
            cancel: Arc::default(),
            worker: RefCell::default(),
            totals: Cell::default(),
        });
        app.window.set_rows(ModelRc::from(app.rows.clone()));

        let weak = Rc::downgrade(&app);
        let with_app = move |action: fn(&Rc<App>)| {
            let weak = weak.clone();
            move || {
                if let Some(app) = weak.upgrade() {
                    action(&app);
                }
            }
        };
        app.window.on_start(with_app(App::start));
        app.window.on_cancel(with_app(App::cancel));
        app.window.on_clear(with_app(App::clear));

        let weak = Rc::downgrade(&app);
        app.window.window().on_winit_window_event(move |_, event| {
            if let Some(app) = weak.upgrade() {
                match event {
                    WindowEvent::HoveredFile(_) => app.window.set_drop_hover(true),
                    WindowEvent::HoveredFileCancelled => app.window.set_drop_hover(false),
                    WindowEvent::DroppedFile(path) => {
                        app.window.set_drop_hover(false);
                        app.add(path.clone());
                    }
                    _ => {}
                }
            }
            EventResult::Propagate
        });
        APP.set(Some(app.clone()));
        Ok(app)
    }

    /// Stops the work and waits for it, so closing the window can't leave half a file behind.
    pub fn finish(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        APP.take();
    }

    pub fn add(self: &Rc<Self>, path: PathBuf) {
        if !path.is_dir() {
            self.add_file(path);
            return self.refresh();
        }
        // A folder can hold a great many files, so look through it without freezing the window.
        self.window.set_status("Looking for PDFs…".into());
        thread::spawn(move || {
            let mut found = vec![];
            find_pdfs(&path, &mut found);
            on_ui(move |app| {
                let none = found.is_empty();
                for file in found {
                    app.add_file(file);
                }
                app.refresh();
                if none && !app.window.get_running() {
                    app.window.set_status("There are no PDFs in that folder.".into());
                }
            });
        });
    }

    fn add_file(&self, path: PathBuf) {
        if self.files.borrow().contains(&path) {
            return;
        }
        let text = |part: Option<&std::ffi::OsStr>| part.unwrap_or_default().to_string_lossy().as_ref().into();
        self.rows.push(Row {
            name: text(path.file_name()),
            folder: text(path.parent().map(Path::as_os_str)),
            size: fs::metadata(&path).map(|m| readable_size(m.len() as usize)).unwrap_or_default().into(),
            ..Default::default()
        });
        self.files.borrow_mut().push(path);
    }

    fn next_waiting(&self) -> Option<usize> {
        self.rows.iter().position(|row| row.state == State::Waiting)
    }

    fn update(&self, index: usize, change: impl FnOnce(&mut Row)) {
        if let Some(mut row) = self.rows.row_data(index) {
            change(&mut row);
            self.rows.set_row_data(index, row);
        }
    }

    fn start(self: &Rc<Self>) {
        if self.window.get_running() || self.rows.row_count() == 0 {
            return;
        }
        if self.next_waiting().is_none() {
            self.totals.set(Totals::default());
            for index in 0..self.rows.row_count() {
                self.update(index, |row| {
                    row.state = State::Waiting;
                    row.result = "".into();
                    row.saved = "".into();
                });
            }
        }
        self.cancel.store(false, Ordering::Relaxed);
        self.window.set_cancelling(false);
        self.window.set_running(true);
        self.shrink_next();
    }

    fn cancel(self: &Rc<Self>) {
        if self.window.get_running() {
            self.cancel.store(true, Ordering::Relaxed);
            self.window.set_cancelling(true);
        }
    }

    fn clear(self: &Rc<Self>) {
        if !self.window.get_running() {
            self.rows.set_vec(vec![]);
            self.files.borrow_mut().clear();
            self.totals.set(Totals::default());
            self.refresh();
        }
    }

    /// Files dropped during a run are waiting too, so they get their turn.
    fn shrink_next(self: &Rc<Self>) {
        let next = self.next_waiting().filter(|_| !self.cancel.load(Ordering::Relaxed));
        let Some(index) = next else {
            self.window.set_running(false);
            self.refresh();
            return self.window.set_status(self.summary().into());
        };
        self.update(index, |row| {
            row.state = State::Working;
            row.progress = 0.0;
        });
        self.show_progress(0.0);

        let path = self.files.borrow()[index].clone();
        let cancel = self.cancel.clone();
        let level = match self.window.get_level() {
            0 => Level::Best,
            2 => Level::Smallest,
            _ => Level::Balanced,
        };
        let worker = thread::spawn(move || {
            let percent = AtomicU32::new(0);
            let progress = |share: f32| {
                let now = (share * 100.0) as u32;
                // Reports come from several threads: skip repeats and late ones.
                if percent.fetch_max(now, Ordering::Relaxed) < now {
                    on_ui(move |app| {
                        app.update(index, |row| row.progress = row.progress.max(share));
                        app.show_progress(share);
                    });
                }
            };
            let control = Control { cancel: Some(&cancel), progress: Some(&progress) };
            let outcome = shrink(&path, level, &control);
            on_ui(move |app| app.finished(index, outcome));
        });
        self.worker.replace(Some(worker));
    }

    fn finished(self: &Rc<Self>, index: usize, outcome: Outcome) {
        let mut totals = self.totals.get();
        totals.finished += 1;
        self.update(index, |row| match outcome {
            Outcome::Shrunk { before, after, repaired } => {
                totals.shrunk += 1;
                totals.saved += before - after;
                row.state = State::Done;
                row.size = readable_size(before).into();
                row.result = readable_size(after).into();
                row.saved = format!("{}% smaller", percent_saved(before, after)).into();
                if repaired {
                    row.saved = format!("{}, repaired: check it", row.saved).into();
                }
            }
            Outcome::Unchanged => {
                totals.unchanged += 1;
                row.state = State::Unchanged;
                row.result = "Left alone: this level can't make it smaller".into();
            }
            Outcome::Failed(reason) => {
                totals.failed += 1;
                row.state = State::Failed;
                row.result = format!("Skipped: {reason}").into();
            }
            Outcome::Cancelled => {
                totals.finished -= 1;
                row.state = State::Waiting;
            }
        });
        self.totals.set(totals);
        self.shrink_next();
    }

    fn show_progress(&self, share: f32) {
        let finished = self.totals.get().finished;
        let waiting = self.rows.iter().filter(|r| matches!(r.state, State::Waiting | State::Working)).count();
        let total = finished + waiting;
        self.window.set_progress((finished as f32 + share) / total.max(1) as f32);
        self.window.set_status(format!("Shrinking {} of {total}", (finished + 1).min(total)).into());
    }

    fn refresh(&self) {
        if self.window.get_running() {
            return;
        }
        let count = self.rows.row_count();
        self.window.set_action(if count > 0 && self.next_waiting().is_none() { "Shrink again" } else { "Shrink" }.into());
        self.window.set_status(match count {
            0 => "".into(),
            1 => "1 PDF. The smaller copy is saved next to it.".into(),
            _ => format!("{count} PDFs. The smaller copies are saved next to them.").into(),
        });
    }

    fn summary(&self) -> String {
        let totals = self.totals.get();
        let mut parts = vec![];
        if self.cancel.load(Ordering::Relaxed) {
            parts.push("Cancelled".to_string());
        }
        if totals.shrunk > 0 {
            parts.push(format!("{} shrunk, {} saved", totals.shrunk, readable_size(totals.saved)));
        }
        if totals.unchanged > 0 {
            parts.push(format!("{} left alone", totals.unchanged));
        }
        if totals.failed > 0 {
            parts.push(format!("{} skipped", totals.failed));
        }
        parts.join(" · ")
    }
}

fn percent_saved(before: usize, after: usize) -> usize {
    // Rounded down, so nothing ever claims to be 100% smaller.
    (before - after) * 100 / before
}

fn shrink(path: &Path, level: Level, control: &Control) -> Outcome {
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(error) => return Outcome::Failed(format!("it can't be opened ({error})")),
    };
    match squeeze(&data, level, control) {
        Ok(result) => match output::save(path, path.parent().unwrap_or(Path::new("")), &result.data) {
            Ok(_) => Outcome::Shrunk { before: data.len(), after: result.data.len(), repaired: result.repaired },
            Err(error) => Outcome::Failed(format!("the new copy can't be saved ({error})")),
        },
        Err(Error::AlreadySmall) => Outcome::Unchanged,
        Err(Error::Cancelled) => Outcome::Cancelled,
        Err(reason) => Outcome::Failed(reason.to_string()),
    }
}

/// PDFs in a folder and its subfolders, by name. Links aren't followed, as they can go in circles.
fn find_pdfs(folder: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(folder) else { return };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let path = entry.path();
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => find_pdfs(&path, found),
            Ok(kind) if kind.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) => {
                found.push(path);
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_searched_for_pdfs_only() {
        let folder = std::env::temp_dir().join(format!("pdfsqueeze-find-{}", std::process::id()));
        fs::create_dir_all(folder.join("inner")).unwrap();
        for name in ["b.PDF", "a.pdf", "notes.txt", "pdf", "inner/c.pdf"] {
            fs::write(folder.join(name), "").unwrap();
        }
        let mut found = vec![];
        find_pdfs(&folder, &mut found);
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(found, ["a.pdf", "b.PDF", "inner/c.pdf"].map(|name| folder.join(name)));
    }

    #[test]
    fn savings_are_never_overstated() {
        assert_eq!(percent_saved(1000, 1), 99);
        assert_eq!(percent_saved(100, 99), 1);
    }
}
