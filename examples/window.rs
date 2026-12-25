//! Uses the real window the way a person would, checks what happens, and saves pictures of it:
//! `cargo run --example window -- <folder with PDFs> <folder for pictures>`
//!
//! A folder that doesn't exist yet is filled with sample PDFs. The smaller copies end up next to
//! the PDFs, so give it a folder made for this, with at least three PDFs that can be shrunk.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use jpeg_encoder::{ColorType, Encoder};
use lopdf::{Dictionary, Document, Object, Stream, dictionary};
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
    if !input.exists() {
        make_samples(&input)?;
    }

    let app = App::new()?;
    app.window.show()?;
    let mut step = 0;
    let mut since = Instant::now();
    let timer = slint::Timer::default();
    let user = app.clone();
    timer.start(slint::TimerMode::Repeated, Duration::from_millis(15), move || {
        assert!(since.elapsed() < Duration::from_secs(120), "step {step} never finished");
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
            if since.elapsed() < Duration::from_millis(500) {
                return false; // the button is still fading in
            }
            save("3-files.png");
            // The same folder again adds nothing.
            let before = window.get_rows().row_count();
            let first = window.get_rows().row_data(0).expect("a file").name;
            app.add(input.join(first.as_str()));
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
            let expected = format!("{} shrunk", count(State::Done));
            assert!(window.get_status().starts_with(&expected), "{}", window.get_status());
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

/// PDFs with a grainy picture on every page, like scans and photos.
fn make_samples(folder: &Path) -> anyhow::Result<()> {
    std::fs::create_dir_all(folder)?;
    let samples = [
        ("Apartment lease", 3, 2000, 88, 5),
        ("Holiday photo book", 4, 2200, 92, 4),
        ("Insurance claim", 2, 1900, 90, 5),
        ("Kitchen renovation quotes", 3, 1800, 85, 4),
        ("Recipe collection", 3, 2100, 90, 5),
        ("Tax receipts 2025", 4, 2000, 82, 4),
    ];
    let mut seed = 7u32;
    for (name, pages, width, quality, grain) in samples {
        let height = width * 11 / 8;
        let mut doc = Document::with_version("1.4");
        let tree = doc.new_object_id();
        let mut kids: Vec<Object> = vec![];
        for page in 0..pages {
            let pixels: Vec<u8> = (0..width * height)
                .map(|i| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    let shade = (i % width + i / width * (page + 1)) * 200 / (width + height * (page + 1));
                    shade as u8 + (seed >> (32 - grain)) as u8
                })
                .collect();
            let mut jpeg = vec![];
            Encoder::new(&mut jpeg, quality).encode(&pixels, width as u16, height as u16, ColorType::Luma)?;
            let picture = doc.add_object(Stream::new(
                dictionary! {
                    "Type" => "XObject", "Subtype" => "Image", "Width" => width as i64, "Height" => height as i64,
                    "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8, "Filter" => "DCTDecode",
                },
                jpeg,
            ));
            let content = Stream::new(Dictionary::new(), b"q 576 0 0 792 0 0 cm /I Do Q".to_vec());
            let content = doc.add_object(content);
            let page = doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => tree, "Contents" => content,
                "MediaBox" => vec![0.into(), 0.into(), 576.into(), 792.into()],
                "Resources" => dictionary! { "XObject" => dictionary! { "I" => picture } },
            });
            kids.push(page.into());
        }
        doc.set_object(tree, dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => pages as i64 });
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => tree });
        doc.trailer.set("Root", catalog);
        doc.save(folder.join(format!("{name}.pdf")))?;
    }
    Ok(())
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
