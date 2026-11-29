//! Languages that are read by rules, where others have a grammar: a rule
//! is a regular expression and the kinds of syntax of what it matches.
//! The rules are given when the editor runs, by code that extends it, for
//! the many formats of configuration files that are not worth a grammar.
//!
//! A line is read from its start: of the rules, the one that matches
//! first in what is left of the line takes its match, and the reading
//! goes on after it. So a `#` within a string does not start a comment,
//! if a rule for strings is there to take the string. No rule sees more
//! than one line.

use std::ops::Range;

use amacs_text::Text;
use regex::Regex;

use crate::highlight::Highlight;
use crate::syntax::Highlights;

/// Lines longer than this many bytes are left as they are: they are not
/// what a person wrote, and reading them holds up the drawing.
const MAX_LINE_BYTES: usize = 10_000;

/// A rule as it is given: a regular expression, and for each group of it
/// that is to be drawn, the number of the group and the name of its kind
/// of syntax. Group 0 is the whole match. A rule that draws nothing takes
/// its match all the same, which keeps other rules from it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuleSpec {
    pub pattern: String,
    pub paints: Vec<(usize, String)>,
}

#[derive(Debug)]
struct Rule {
    regex: Regex,
    paints: Vec<(usize, Highlight)>,
}

impl Rule {
    /// Where the rule first matches some text at or after a byte of a
    /// line. A match of no text is none: it would take nothing, and keep
    /// the rules after this one from what is there.
    fn find(&self, line: &str, mut at: usize) -> Option<Range<usize>> {
        loop {
            let found = self.regex.find_at(line, at)?;
            if !found.is_empty() {
                return Some(found.range());
            }
            at = found.end() + line[found.end()..].chars().next()?.len_utf8();
        }
    }
}

/// The rules of a language, in the order that decides between two that
/// match at the same place.
#[derive(Debug)]
pub(crate) struct Rules {
    rules: Vec<Rule>,
    /// What the rules were made from.
    pub(crate) specs: Vec<RuleSpec>,
}

impl Rules {
    /// Compiles rules, or says what is wrong with the first that is.
    pub(crate) fn new(specs: Vec<RuleSpec>) -> Result<Self, String> {
        let rules = specs
            .iter()
            .map(|spec| {
                let regex = Regex::new(&spec.pattern)
                    .map_err(|error| format!("The rule {:?}: {error}", spec.pattern))?;
                let paints = spec
                    .paints
                    .iter()
                    .map(|(group, name)| {
                        if *group >= regex.captures_len() {
                            return Err(format!(
                                "The rule {:?} has no group {group}",
                                spec.pattern
                            ));
                        }
                        let highlight = Highlight::from_name(name).ok_or_else(|| {
                            format!(
                                "The rule {:?}: {name} is not a kind of syntax",
                                spec.pattern
                            )
                        })?;
                        Ok((*group, highlight))
                    })
                    .collect::<Result<Vec<_>, String>>()?;
                Ok(Rule { regex, paints })
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Self { rules, specs })
    }

    /// Paints the highlights of a line, which starts at byte `start` of
    /// the whole text.
    fn paint_line(&self, line: &str, start: usize, out: &mut Highlights) {
        // Where each rule next matches: not looked for yet, nowhere in the
        // rest of the line, or at these bytes.
        let mut next: Vec<Option<Option<Range<usize>>>> = vec![None; self.rules.len()];
        let mut at = 0;
        while at < line.len() {
            let mut first: Option<(usize, Range<usize>)> = None;
            for (index, rule) in self.rules.iter().enumerate() {
                if !matches!(&next[index], Some(Some(known)) if known.start >= at)
                    && next[index] != Some(None)
                {
                    next[index] = Some(rule.find(line, at));
                }
                if let Some(Some(found)) = &next[index]
                    && first
                        .as_ref()
                        .is_none_or(|(_, best)| found.start < best.start)
                {
                    first = Some((index, found.clone()));
                }
            }
            let Some((index, found)) = first else {
                break;
            };
            let rule = &self.rules[index];
            if let [(0, highlight)] = rule.paints[..] {
                out.fill(start + found.start..start + found.end, Some(highlight));
            } else if !rule.paints.is_empty()
                && let Some(groups) = rule.regex.captures_at(line, found.start)
            {
                for (group, highlight) in &rule.paints {
                    if let Some(part) = groups.get(*group) {
                        out.fill(start + part.start()..start + part.end(), Some(*highlight));
                    }
                }
            }
            at = found.end;
        }
    }

    /// Paints the highlights of the lines of a range of bytes that are
    /// among those asked for. The range starts where a line does: it is
    /// the whole text, or a piece of a text in another language.
    pub(crate) fn paint(&self, text: &Text, range: Range<usize>, out: &mut Highlights) {
        let shown = out.range();
        let from = shown.start.max(range.start);
        let to = shown.end.min(range.end);
        if from >= to {
            return;
        }
        let mut line = String::new();
        let mut number = text.byte_to_line(from);
        while number < text.len_lines() {
            let start = text.line_to_byte(number).max(range.start);
            if start >= to {
                break;
            }
            number += 1;
            let end = if number < text.len_lines() {
                text.line_to_byte(number)
            } else {
                text.len_bytes()
            }
            .min(range.end);
            if end - start > MAX_LINE_BYTES {
                continue;
            }
            line.clear();
            line.extend(text.byte_chunks(start..end));
            if line.ends_with('\n') {
                line.pop();
            }
            self.paint_line(&line, start, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(specs: &[(&str, &[(usize, &str)])]) -> Rules {
        let specs = specs
            .iter()
            .map(|(pattern, paints)| RuleSpec {
                pattern: (*pattern).to_owned(),
                paints: paints
                    .iter()
                    .map(|(group, name)| (*group, (*name).to_owned()))
                    .collect(),
            })
            .collect();
        Rules::new(specs).expect("rules that compile")
    }

    /// The text with each highlighted run written as `«name|text»`.
    fn marked(rules: &Rules, source: &str) -> String {
        let text = Text::from(source);
        let mut out = Highlights::plain(0..text.len_bytes());
        rules.paint(&text, 0..text.len_bytes(), &mut out);
        let mut marked = String::new();
        let mut open = None;
        for (byte, c) in source.char_indices() {
            let highlight = out.get(byte).filter(|_| c != '\n');
            if highlight != open {
                if open.is_some() {
                    marked.push('»');
                }
                if let Some(highlight) = highlight {
                    marked.push_str(&format!("«{}|", highlight.name()));
                }
                open = highlight;
            }
            marked.push(c);
        }
        if open.is_some() {
            marked.push('»');
        }
        marked
    }

    #[test]
    fn the_rule_that_matches_first_in_the_line_takes_its_match() {
        let rules = rules(&[
            ("#.*", &[(0, "comment")]),
            (r#""[^"]*""#, &[(0, "string")]),
            (r"\b\d+\b", &[(0, "number")]),
        ]);
        // The # in the string starts no comment, and the number in the
        // comment is no number.
        assert_eq!(
            marked(&rules, "a = \"x # y\" 12 # 34\nb = 5\n"),
            "a = «string|\"x # y\"» «number|12» «comment|# 34»\nb = «number|5»\n"
        );
    }

    #[test]
    fn groups_are_drawn_each_as_its_kind_and_the_earlier_rule_decides() {
        let rules = rules(&[
            (r"^\s*(\w+)\s*(=)", &[(1, "property"), (2, "operator")]),
            (r"\w+", &[(0, "constant")]),
        ]);
        assert_eq!(
            marked(&rules, "key = value\n"),
            "«property|key» «operator|=» «constant|value»\n"
        );
    }

    #[test]
    fn a_rule_that_draws_nothing_keeps_others_from_its_match() {
        let rules = rules(&[(r"`[^`]*`", &[]), (r"\d+", &[(0, "number")])]);
        assert_eq!(marked(&rules, "1 `2` 3"), "«number|1» `2` «number|3»");
    }

    #[test]
    fn a_rule_that_matches_nothing_does_not_stop_the_reading() {
        let rules = rules(&[(r"x*", &[(0, "keyword")]), (r"é", &[(0, "string")])]);
        assert_eq!(marked(&rules, "aéxx"), "a«string|é»«keyword|xx»");
    }

    #[test]
    fn what_is_wrong_with_a_rule_is_said() {
        let bad = |pattern: &str, group: usize, kind: &str| {
            Rules::new(vec![RuleSpec {
                pattern: pattern.to_owned(),
                paints: vec![(group, kind.to_owned())],
            }])
            .expect_err("a rule that is wrong")
        };
        assert!(bad("(", 0, "comment").contains("The rule \"(\""));
        assert!(bad("a", 1, "comment").contains("no group 1"));
        assert!(bad("a", 0, "colourful").contains("colourful is not a kind"));
    }

    #[test]
    fn only_the_lines_asked_for_are_painted() {
        let rules = rules(&[(r"\d+", &[(0, "number")])]);
        let text = Text::from("1\n22\n333\n");
        let mut out = Highlights::plain(2..4);
        rules.paint(&text, 0..text.len_bytes(), &mut out);
        assert_eq!(out.get(2), Some(Highlight::Number));
        assert_eq!(out.get(3), Some(Highlight::Number));
        assert_eq!(out.get(5), None);
    }
}
