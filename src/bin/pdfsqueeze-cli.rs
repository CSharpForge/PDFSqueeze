use std::path::PathBuf;
use std::process::ExitCode;
use std::{env, fs};

use anyhow::{Context, Result, bail};
use pdfsqueeze::{Control, Level, output, readable_size, squeeze};

const USAGE: &str = "Usage: pdfsqueeze-cli [--level best|balanced|smallest] [--out <folder>] <file.pdf>...";

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::from(2)
        }
    }
}

fn run() -> Result<bool> {
    let mut level = Level::Balanced;
    let mut folder: Option<PathBuf> = None;
    let mut files: Vec<PathBuf> = vec![];
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--level") => {
                level = match args.next().as_deref().and_then(|l| l.to_str()) {
                    Some("best") => Level::Best,
                    Some("balanced") => Level::Balanced,
                    Some("smallest") => Level::Smallest,
                    _ => bail!("The level is best, balanced or smallest.\n{USAGE}"),
                }
            }
            Some("--out") => folder = Some(args.next().context(USAGE)?.into()),
            Some(option) if option.starts_with("--") => bail!("Unknown option {option}.\n{USAGE}"),
            _ => files.push(arg.into()),
        }
    }
    if files.is_empty() {
        bail!(USAGE);
    }

    let mut all_fine = true;
    for file in &files {
        let shown = file.display();
        let data = match fs::read(file) {
            Ok(data) => data,
            Err(error) => {
                println!("{shown}: can't be opened: {error}");
                all_fine = false;
                continue;
            }
        };
        match squeeze(&data, level, &Control::default()) {
            Ok(result) => {
                let folder = folder.clone().unwrap_or_else(|| file.parent().unwrap_or(file).to_path_buf());
                let path = output::save(file, &folder, &result.data)
                    .with_context(|| format!("Can't save to {}", folder.display()))?;
                let saved = 100.0 - result.data.len() as f64 / data.len() as f64 * 100.0;
                println!(
                    "{shown}: {} -> {} ({saved:.0}% smaller, {} of {} images changed) {}",
                    readable_size(data.len()),
                    readable_size(result.data.len()),
                    result.images_changed,
                    result.images,
                    path.display()
                );
                if result.repaired {
                    println!("  The original was slightly damaged and was repaired. Check the new copy.");
                }
            }
            Err(pdfsqueeze::Error::AlreadySmall) => println!("{shown}: left alone, this level can't make it smaller"),
            Err(reason) => {
                println!("{shown}: skipped, {reason}");
                all_fine = false;
            }
        }
    }
    Ok(all_fine)
}
