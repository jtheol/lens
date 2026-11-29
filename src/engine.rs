pub const ANNOTATION_PREFIX: &str = "// ↳";

#[derive(Debug, Clone)]
pub struct Edit {
    pub start_byte: usize,
    pub end_byte: usize,
    pub replacement: String,
}

#[derive(Debug, Clone)]
pub struct Dedent {
    pub start_byte: usize,
    pub end_byte: usize,
    pub amount: usize,
}

#[derive(Debug, Default)]
pub struct Changes {
    pub edits: Vec<Edit>,
    pub dedents: Vec<Dedent>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    pub text: String,
    pub origin: Option<usize>,
}

pub fn apply(source: &str, changes: Changes) -> Vec<Line> {
    let Changes { mut edits, dedents } = changes;
    edits.sort_by(|a, b| {
        a.start_byte
            .cmp(&b.start_byte)
            .then_with(|| b.end_byte.cmp(&a.end_byte))
    });

    let mut builder = LineBuilder::new(source, &dedents);
    let mut cursor = 0;

    for edit in edits {
        if edit.start_byte < cursor {
            continue;
        }
        builder.copy(cursor, edit.start_byte);
        builder.insert(&edit.replacement, edit.start_byte);
        cursor = edit.end_byte;
    }

    builder.copy(cursor, source.len());
    builder.finish()
}

#[cfg(test)]
pub fn to_text(lines: &[Line]) -> String {
    lines.iter().map(|l| format!("{}\n", l.text)).collect()
}

pub fn expand_to_full_line(source: &str, start: usize, end: usize) -> (usize, usize) {
    let bytes = source.as_bytes();
    let (line_start, starts_line) = back_over_spaces(bytes, start);
    let (line_end, ends_line) = skip_line_end(bytes, end);

    if starts_line && ends_line {
        (line_start, line_end)
    } else {
        (start, skip_spaces(bytes, end))
    }
}

pub fn back_over_spaces(bytes: &[u8], mut pos: usize) -> (usize, bool) {
    while pos > 0 && matches!(bytes[pos - 1], b' ' | b'\t') {
        pos -= 1;
    }
    (pos, pos == 0 || bytes[pos - 1] == b'\n')
}

pub fn skip_line_end(bytes: &[u8], pos: usize) -> (usize, bool) {
    let pos = skip_spaces(bytes, pos);
    if bytes[pos..].starts_with(b"\r\n") {
        (pos + 2, true)
    } else if bytes[pos..].starts_with(b"\n") {
        (pos + 1, true)
    } else {
        (pos, pos == bytes.len())
    }
}

fn skip_spaces(bytes: &[u8], mut pos: usize) -> usize {
    while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t') {
        pos += 1;
    }
    pos
}

struct LineBuilder<'a> {
    source: &'a str,
    dedents: &'a [Dedent],
    line_starts: Vec<usize>,
    lines: Vec<Line>,
    text: String,
    anchor: usize,
    content_origin: Option<Option<usize>>,
    any_source: Option<usize>,
}

impl<'a> LineBuilder<'a> {
    fn new(source: &'a str, dedents: &'a [Dedent]) -> Self {
        let line_starts = std::iter::once(0)
            .chain(source.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        Self {
            source,
            dedents,
            line_starts,
            lines: Vec::new(),
            text: String::new(),
            anchor: 0,
            content_origin: None,
            any_source: None,
        }
    }

    fn copy(&mut self, start: usize, end: usize) {
        let source = self.source;
        if self.text.is_empty() && (start == 0 || source.as_bytes()[start - 1] == b'\n') {
            self.anchor = start;
        }

        let mut pos = start;
        while pos < end {
            match source[pos..end].find('\n') {
                Some(i) => {
                    self.push(&source[pos..pos + i], Some(pos));
                    self.any_source.get_or_insert(pos + i);
                    self.end_line(pos + i + 1);
                    pos += i + 1;
                }
                None => {
                    self.push(&source[pos..end], Some(pos));
                    pos = end;
                }
            }
        }
    }

    fn insert(&mut self, text: &str, at: usize) {
        let mut parts = text.split('\n');
        if let Some(first) = parts.next() {
            self.push(first, None);
        }
        for part in parts {
            self.end_line(at);
            self.push(part, None);
        }
    }

    fn push(&mut self, piece: &str, from: Option<usize>) {
        if piece.is_empty() {
            return;
        }
        if let Some(offset) = from {
            self.any_source.get_or_insert(offset);
        }
        if self.content_origin.is_none()
            && let Some(i) = piece.find(|c: char| !c.is_whitespace())
        {
            self.content_origin = Some(from.map(|offset| offset + i));
        }
        self.text.push_str(piece);
    }

    fn end_line(&mut self, next_anchor: usize) {
        let mut text = std::mem::take(&mut self.text);
        if text.ends_with('\r') {
            text.pop();
        }

        let amount: usize = self
            .dedents
            .iter()
            .filter(|d| d.start_byte <= self.anchor && self.anchor < d.end_byte)
            .map(|d| d.amount)
            .sum();
        let strip = text
            .bytes()
            .take(amount)
            .take_while(|b| matches!(b, b' ' | b'\t'))
            .count();
        text.drain(..strip);

        let origin_byte = self.content_origin.unwrap_or(self.any_source);
        let origin = origin_byte.map(|b| self.line_starts.partition_point(|&s| s <= b));
        self.lines.push(Line { text, origin });

        self.anchor = next_anchor;
        self.content_origin = None;
        self.any_source = None;
    }

    fn finish(mut self) -> Vec<Line> {
        if !self.text.is_empty() {
            let anchor = self.anchor;
            self.end_line(anchor);
        }
        self.lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(start: usize, end: usize, replacement: &str) -> Edit {
        Edit {
            start_byte: start,
            end_byte: end,
            replacement: replacement.into(),
        }
    }

    #[test]
    fn replaces_a_range() {
        let changes = Changes {
            edits: vec![edit(0, 5, "bye")],
            dedents: vec![],
        };
        assert_eq!(to_text(&apply("hello world", changes)), "bye world\n");
    }

    #[test]
    fn larger_overlapping_edit_wins() {
        let changes = Changes {
            edits: vec![edit(2, 4, "x"), edit(0, 6, "y")],
            dedents: vec![],
        };
        assert_eq!(to_text(&apply("abcdefgh", changes)), "ygh\n");
    }

    #[test]
    fn tracks_original_line_numbers() {
        let changes = Changes {
            edits: vec![edit(2, 4, "// note\n")],
            dedents: vec![],
        };
        let lines = apply("a\nb\nc\n", changes);
        let origins: Vec<_> = lines.iter().map(|l| l.origin).collect();
        assert_eq!(origins, [Some(1), None, Some(3)]);
    }

    #[test]
    fn dedents_add_up() {
        let source = "x\n    y\n";
        let changes = Changes {
            edits: vec![],
            dedents: vec![
                Dedent {
                    start_byte: 2,
                    end_byte: 8,
                    amount: 2,
                },
                Dedent {
                    start_byte: 0,
                    end_byte: 8,
                    amount: 1,
                },
            ],
        };
        assert_eq!(to_text(&apply(source, changes)), "x\n y\n");
    }

    #[test]
    fn expands_only_when_alone_on_the_line() {
        let source = "  a();\nb(); c();\n";
        assert_eq!(expand_to_full_line(source, 2, 6), (0, 7));
        assert_eq!(expand_to_full_line(source, 12, 16), (12, 16));
        assert_eq!(expand_to_full_line(source, 7, 11), (7, 12));
    }
}
