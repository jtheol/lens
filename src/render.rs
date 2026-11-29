use std::io::IsTerminal;
use std::path::Path;

use anyhow::{Context, Result};
use clap::ValueEnum;
use syntect::easy::HighlightLines;
use syntect::util::as_24_bit_terminal_escaped;
use two_face::theme::LazyThemeSet;

use crate::engine::{ANNOTATION_PREFIX, Line};
use crate::langs::TargetLang;

const RESET: &str = "\x1b[0m";
const BOLD: &str = "\x1b[1m";
const DIM: &str = "\x1b[2m";
const ANNOTATION: &str = "\x1b[3;38;2;229;192;123m";

#[derive(Debug, Clone, Copy, ValueEnum)]
pub enum ColorChoice {
    Auto,
    Always,
    Never,
}

impl ColorChoice {
    pub fn enabled(self) -> bool {
        match self {
            Self::Always => true,
            Self::Never => false,
            Self::Auto => {
                std::io::stdout().is_terminal()
                    && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
            }
        }
    }
}

pub struct View<'a> {
    pub color: bool,
    pub header: bool,
    pub line_numbers: bool,
    pub theme: &'a str,
}

pub fn render(
    lines: &[Line],
    lang: TargetLang,
    path: &Path,
    view: &View,
) -> Result<String> {
    let gutter_width = if view.line_numbers {
        let last = lines.iter().filter_map(|l| l.origin).max().unwrap_or(1);
        last.to_string().len()
    } else {
        0
    };

    let code = if view.color {
        highlight(lines, lang, view.theme)?
    } else {
        lines.iter().map(|l| l.text.clone()).collect()
    };

    let mut out = String::new();
    if view.header {
        out.push_str(&header(lines, path, view.color, gutter_width));
    }
    for (line, code) in lines.iter().zip(code) {
        if view.line_numbers {
            out.push_str(&gutter(line.origin, gutter_width, view.color));
        }
        out.push_str(&code);
        out.push('\n');
    }
    Ok(out)
}

fn styled(text: &str, style: &str, color: bool) -> String {
    if color {
        format!("{style}{text}{RESET}")
    } else {
        text.to_string()
    }
}

fn header(lines: &[Line], path: &Path, color: bool, gutter_width: usize) -> String {
    let title = styled(&path.display().to_string(), BOLD, color);

    let gutter = if gutter_width > 0 {
        gutter_width + 3
    } else {
        0
    };
    let widest = lines
        .iter()
        .map(|l| l.text.chars().count())
        .max()
        .unwrap_or(0)
        + gutter;
    let rule = "─".repeat(widest.clamp(40, 100));

    format!("{title}\n{}\n", styled(&rule, DIM, color))
}

fn gutter(origin: Option<usize>, width: usize, color: bool) -> String {
    let number = origin.map_or(String::new(), |n| n.to_string());
    styled(&format!("{number:>width$} │ "), DIM, color)
}

fn highlight(lines: &[Line], lang: TargetLang, theme_name: &str) -> Result<Vec<String>> {
    let syntaxes = two_face::syntax::extra_newlines();
    let themes = LazyThemeSet::from(two_face::theme::extra());
    let theme = themes.get(theme_name).with_context(|| {
        let names: Vec<&str> = themes.theme_names().collect();
        format!(
            "Unknown theme {theme_name:?}. Available: {}",
            names.join(", ")
        )
    })?;
    let syntax = syntaxes
        .find_syntax_by_extension(lang.extension())
        .unwrap_or_else(|| syntaxes.find_syntax_plain_text());

    let mut highlighter = HighlightLines::new(syntax, theme);
    let mut out = Vec::with_capacity(lines.len());

    for line in lines {
        let with_newline = format!("{}\n", line.text);
        let ranges = highlighter.highlight_line(&with_newline, &syntaxes)?;
        let trimmed = line.text.trim_start();

        if trimmed.starts_with(ANNOTATION_PREFIX) {
            let indent = &line.text[..line.text.len() - trimmed.len()];
            out.push(format!("{indent}{ANNOTATION}{trimmed}{RESET}"));
        } else {
            let escaped = as_24_bit_terminal_escaped(&ranges, false);
            out.push(format!("{}{RESET}", escaped.trim_end_matches('\n')));
        }
    }

    Ok(out)
}
