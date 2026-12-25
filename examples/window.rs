//! Uses the real window the way a person would, checks what happens, and saves pictures of it:
//! `cargo run --example window -- <folder with PDFs> <folder for pictures>`
//!
//! The smaller copies end up next to the PDFs, so give it a folder made for this, with at least
//! three PDFs that can be shrunk.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use pdfsqueeze::app::App;
use pdfsqueeze::ui::State;
use slint::platform::{Key, PointerEventButton, WindowEvent as Input};
use slint::winit_030::{WinitWindowAccessor, invoke_from_active_event_loop, winit};
use winit::{event::WindowEvent, window::Theme};
use slint::{ComponentHandle, LogicalPosition, Model};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let input = std::path::absolute(args.next().expect("a folder with PDFs"))?;
    let pictures = PathBuf::from(args.next().expect("a folder for pictures"));
    std::fs::create_dir_all(&pictures)?;

    let app = App::new()?;
    app.window.show()?;
    let mut step = 0;
    let mut since = Instant::now();
    let timer = slint::Timer::default();
    let user = app.clone();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(15), move || {
        assert!(since.elapsed() < Duration::from_secs(40), "step {step} never finished");
        if use_window(&user, step, since, &input, &pictures) {
            step += 1;
            since = Instant::now();
        }
    });
    slint::run_event_loop()?;
    app.finish();
    println!("Everything worked");
    Ok(())
}

/// Does one step. Returns false to be called again later, while something is still going on.
fn use_window(app: &Rc<App>, step: usize, since: Instant, input: &Path, pictures: &Path) -> bool {
    let window = &app.window;
    let count = |state: State| window.get_rows().iter().filter(|row| row.state == state).count();
    let save = |name: &str| picture(app, &pictures.join(name));
    match step {
        0 => return window.window().has_winit_window() && window.window().size().width > 0,
        1 => {
            save("1-empty.png");
            send(app, WindowEvent::HoveredFile(input.into()));
        }
        2 => {
            if !window.get_drop_hover() {
                return false;
            }
            save("2-drop.png");
            send(app, WindowEvent::DroppedFile(input.into()));
        }
        3 => {
            if window.get_rows().row_count() == 0 {
                return false;
            }
            assert!(!window.get_drop_hover());
            save("3-files.png");
            // The same folder again adds nothing.
            let before = window.get_rows().row_count();
            app.add(input.join("scan-4-pages.pdf"));
            assert_eq!(window.get_rows().row_count(), before);
        }
        4 => {
            // The middle card, then the arrow keys.
            let size = window.window().size().to_logical(window.window().scale_factor());
            click(app, size.width / 2.0, size.height - 100.0);
            assert_eq!(window.get_level(), 1);
            press(app, Key::RightArrow);
            assert_eq!(window.get_level(), 2);
            press(app, Key::LeftArrow);
            press(app, Key::LeftArrow);
            assert_eq!(window.get_level(), 0);
            press(app, Key::RightArrow);
            assert_eq!(window.get_level(), 1);
            click_main_button(app);
            assert!(window.get_running());
        }
        5 => {
            let halfway = window.get_rows().iter().any(|row| row.state == State::Working && row.progress > 0.2);
            if !halfway || count(State::Done) == 0 {
                assert!(window.get_running(), "finished before it could be cancelled");
                return false;
            }
            save("4-working.png");
            click_main_button(app);
            assert!(window.get_cancelling());
        }
        6 => {
            if window.get_running() {
                return false;
            }
            assert_eq!(count(State::Working), 0);
            assert!(count(State::Waiting) > 0);
            assert!(window.get_status().starts_with("Cancelled"));
            assert_eq!(copies(input), count(State::Done), "a cancelled file left something behind");
            save("5-cancelled.png");
            click_main_button(app);
            assert!(window.get_running());
        }
        7 => {
            if window.get_running() {
                return false;
            }
            assert_eq!(count(State::Waiting) + count(State::Working), 0);
            assert_eq!(copies(input), count(State::Done));
            println!("{}", window.get_status());
        }
        // Buttons fade between states, so give them a moment before the last pictures.
        8 => return since.elapsed() > Duration::from_millis(500),
        9 => {
            save("6-finished.png");
            send(app, WindowEvent::ThemeChanged(Theme::Light));
        }
        10 => return since.elapsed() > Duration::from_millis(500),
        11 => {
            save("7-light.png");
            window.invoke_clear();
            assert_eq!(window.get_rows().row_count(), 0);
            slint::quit_event_loop().unwrap();
        }
        _ => {}
    }
    true
}

fn copies(folder: &Path) -> usize {
    let entries = std::fs::read_dir(folder).unwrap().flatten();
    entries.filter(|e| e.file_name().to_string_lossy().ends_with("-small.pdf")).count()
}

/// Delivers a window event the way the system would.
fn send(app: &Rc<App>, event: WindowEvent) {
    let window = app.window.as_weak();
    invoke_from_active_event_loop(move |event_loop| {
        window.unwrap().window().dispatch_winit_window_event(event_loop, &event).unwrap();
    })
    .unwrap();
}

fn press(app: &App, key: Key) {
    app.window.window().dispatch_event(Input::KeyPressed { text: key.into() });
    app.window.window().dispatch_event(Input::KeyReleased { text: key.into() });
}

fn click_main_button(app: &App) {
    let size = app.window.window().size().to_logical(app.window.window().scale_factor());
    click(app, size.width - 40.0, size.height - 32.0);
}

fn click(app: &App, x: f32, y: f32) {
    let (position, button) = (LogicalPosition::new(x, y), PointerEventButton::Left);
    for event in [
        Input::PointerMoved { position },
        Input::PointerPressed { position, button },
        Input::PointerReleased { position, button },
    ] {
        app.window.window().dispatch_event(event);
    }
}

fn picture(app: &App, path: &Path) {
    let shot = app.window.window().take_snapshot().unwrap();
    let mut rgb: Vec<u8> = vec![];
    shot.as_slice().iter().for_each(|p| rgb.extend([p.r, p.g, p.b]));
    image::save_buffer(path, &rgb, shot.width(), shot.height(), image::ExtendedColorType::Rgb8).unwrap();
}
