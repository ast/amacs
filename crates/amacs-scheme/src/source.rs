//! Source text and positions in it, so that every error can say where.

use std::fmt;
use std::rc::Rc;

/// A stretch of a source file, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Span {
    pub file: u32,
    pub start: u32,
    pub end: u32,
}

/// A position as people give it: lines and columns count from one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Location {
    pub file: Rc<str>,
    pub line: usize,
    pub column: usize,
}

impl fmt::Display for Location {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}:{}", self.file, self.line, self.column)
    }
}

struct SourceFile {
    name: Rc<str>,
    text: Rc<str>,
    /// Byte offset of the start of each line.
    lines: Vec<u32>,
}

/// Every piece of source text that has been read.
#[derive(Default)]
pub struct Sources {
    files: Vec<SourceFile>,
}

impl Sources {
    /// Registers a text under a name and returns its number.
    pub fn add(&mut self, name: &str, text: &str) -> u32 {
        let mut lines = vec![0];
        lines.extend(
            text.bytes()
                .enumerate()
                .filter(|(_, byte)| *byte == b'\n')
                .map(|(index, _)| index as u32 + 1),
        );
        self.files.push(SourceFile {
            name: name.into(),
            text: text.into(),
            lines,
        });
        self.files.len() as u32 - 1
    }

    pub fn location(&self, span: Span) -> Option<Location> {
        let file = self.files.get(span.file as usize)?;
        let line = file.lines.partition_point(|start| *start <= span.start) - 1;
        let line_start = file.lines[line] as usize;
        let upto = (span.start as usize).min(file.text.len());
        let column = file.text.get(line_start..upto)?.chars().count();
        Some(Location {
            file: file.name.clone(),
            line: line + 1,
            column: column + 1,
        })
    }

    /// The whole text of a file.
    pub fn whole(&self, file: u32) -> Option<Rc<str>> {
        self.files.get(file as usize).map(|file| file.text.clone())
    }

    /// The text a span covers.
    pub fn text(&self, span: Span) -> Option<&str> {
        let file = self.files.get(span.file as usize)?;
        file.text.get(span.start as usize..span.end as usize)
    }
}

/// Source text on one line, for a place that shows it among other things:
/// what is blank between its parts is one space, and comments are left
/// out, those between `#|` and `|#` too. What is in a string or between
/// bars stays as it is, and so does a char that is written out.
pub(crate) fn on_one_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    // Whether something blank was passed since what was last written,
    // and whether that was a bracket that opens, after which and before
    // one that closes there is no blank.
    let (mut blank, mut opened) = (false, false);
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {
                blank = true;
                continue;
            }
            ';' => {
                while chars.next_if(|c| *c != '\n').is_some() {}
                blank = true;
                continue;
            }
            '#' if chars.peek() == Some(&'|') => {
                // Such comments can be inside each other.
                chars.next();
                let (mut depth, mut before) = (1, ' ');
                while depth > 0
                    && let Some(c) = chars.next()
                {
                    (depth, before) = match (before, c) {
                        ('|', '#') => (depth - 1, ' '),
                        ('#', '|') => (depth + 1, ' '),
                        _ => (depth, c),
                    };
                }
                blank = true;
                continue;
            }
            _ => {}
        }
        if blank && !out.is_empty() && !opened && !matches!(c, ')' | ']') {
            out.push(' ');
        }
        blank = false;
        opened = matches!(c, '(' | '[');
        out.push(c);
        match c {
            // To the one that ends it, which is not one after a backslash.
            '"' | '|' => {
                while let Some(inner) = chars.next() {
                    out.push(inner);
                    if inner == '\\' {
                        out.extend(chars.next());
                    } else if inner == c {
                        break;
                    }
                }
            }
            // A char such as #\; or #\( or #\ is not what it looks like,
            // and #; is no comment to the end of the line.
            '#' if chars.peek() == Some(&'\\') => {
                out.extend(chars.next());
                out.extend(chars.next());
            }
            '#' if chars.peek() == Some(&';') => out.extend(chars.next()),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spans_become_lines_and_columns() {
        let mut sources = Sources::default();
        let file = sources.add("a.scm", "(a\n  (bö c)\n)");
        let at = |start: u32| {
            let span = Span {
                file,
                start,
                end: start + 1,
            };
            let location = sources.location(span).unwrap();
            (location.line, location.column)
        };
        assert_eq!(at(0), (1, 1));
        assert_eq!(at(5), (2, 3));
        // The ö is two bytes but one column.
        assert_eq!(at(10), (2, 7));
        assert_eq!(at(13), (3, 1));
        let span = Span {
            file,
            start: 5,
            end: 12,
        };
        assert_eq!(sources.text(span), Some("(bö c)"));
        assert_eq!(sources.location(span).unwrap().to_string(), "a.scm:2:3");
    }
}

#[cfg(test)]
mod one_line_tests {
    use super::on_one_line;

    #[test]
    fn source_text_is_brought_onto_one_line() {
        let cases = [
            ("(list 1 2)", "(list 1 2)"),
            ("(list 1\n      2)", "(list 1 2)"),
            (
                "(list 1 ; the first\n      2 ; the second\n      )",
                "(list 1 2)",
            ),
            ("(  f   x )", "(f x)"),
            // What is in a string stays, blanks, semicolons and all.
            ("(f \"a ;  b\n )\" )", "(f \"a ;  b\n )\")"),
            ("(f \"q\\\"  ;\" x)", "(f \"q\\\"  ;\" x)"),
            // And so does a char that is written out.
            ("(list #\\; #\\\"  #\\a)", "(list #\\; #\\\" #\\a)"),
            ("(list #\\ )", "(list #\\ )"),
            ("42", "42"),
            ("(list #\\( x  #\\) y)", "(list #\\( x #\\) y)"),
            ("(list #\\  x)", "(list #\\  x)"),
            // A datum that is commented out is still there to be seen.
            ("(f #;(g  1) 2) ; and a comment", "(f #;(g 1) 2)"),
            ("(f #| one #| two |# ; |# 2\n   #|x|#)", "(f 2)"),
            // Names between bars keep what is in them.
            ("(f |a  b| |x;y| |c\\|  d|)", "(f |a  b| |x;y| |c\\|  d|)"),
            ("[a   b ]", "[a b]"),
            ("  (f)  ", "(f)"),
        ];
        for (text, expected) in cases {
            assert_eq!(on_one_line(text), expected, "{text:?}");
        }
    }
}
