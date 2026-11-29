mod engine;
mod langs;
mod render;

use anyhow::{Context, Result};
use clap::{ArgAction, Parser};
use std::fs;
use std::path::PathBuf;

use langs::{LensOptions, TargetLang};
use render::{ColorChoice, View};

#[derive(Parser, Debug)]
#[command(
    name = "lens",
    version,
    about = "A cli tool that prints a decluttered view of source code."
)]
struct Cli {
    file: PathBuf,
    #[arg(long, default_value_t = true, action = ArgAction::Set,
          num_args = 0..=1, default_missing_value = "true")]
    unwrap_try: bool,
    #[arg(long, default_value_t = true, action = ArgAction::Set,
          num_args = 0..=1, default_missing_value = "true")]
    strip_noise: bool,
    #[arg(long, default_value_t = true, action = ArgAction::Set,
          num_args = 0..=1, default_missing_value = "true")]
    fold_imports: bool,
    #[arg(long, default_value_t = true, action = ArgAction::Set,
          num_args = 0..=1, default_missing_value = "true")]
    annotate: bool,
    #[arg(long, default_value_t = true, action = ArgAction::Set,
          num_args = 0..=1, default_missing_value = "true")]
    header: bool,
    #[arg(short = 'n', long)]
    line_numbers: bool,
    #[arg(long, value_enum, default_value_t = ColorChoice::Auto)]
    color: ColorChoice,
    #[arg(long, default_value = "Monokai Extended")]
    theme: String,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let source = fs::read_to_string(&cli.file)
        .with_context(|| format!("Failed to read file: {}", cli.file.display()))?;

    let lang = TargetLang::from_path(&cli.file)?;

    let opts = LensOptions {
        unwrap_try: cli.unwrap_try,
        strip_noise: cli.strip_noise,
        fold_imports: cli.fold_imports,
        annotate: cli.annotate,
    };

    let changes = langs::collect_changes(lang, &source, &opts)?;
    let lines = engine::apply(&source, changes);

    let view = View {
        color: cli.color.enabled(),
        header: cli.header,
        line_numbers: cli.line_numbers,
        theme: &cli.theme,
    };
    print!("{}", render::render(&lines, lang, &cli.file, &view)?);
    Ok(())
}
