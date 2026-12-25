//! Shrinks PDFs offline, mostly by re-encoding the images inside them.

pub mod app;
mod engine;
mod images;
pub mod output;
mod placement;

pub use engine::{Control, Error, Level, Squeezed, squeeze};

pub mod ui {
    slint::include_modules!();
}

/// A file size the way people read it.
pub fn readable_size(bytes: usize) -> String {
    match bytes {
        0..1_000 => format!("{bytes} bytes"),
        1_000..1_000_000 => format!("{:.0} KB", bytes as f64 / 1e3),
        _ => format!("{:.1} MB", bytes as f64 / 1e6),
    }
}
