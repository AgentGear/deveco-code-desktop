use std::ops::Range;

use regex::{Regex, RegexBuilder};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FindOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
}

fn build_pattern(query: &str, options: FindOptions) -> String {
    let pattern = if options.regex {
        query.to_owned()
    } else {
        regex::escape(query)
    };
    if options.whole_word {
        format!(r"\b(?:{pattern})\b")
    } else {
        pattern
    }
}

pub(crate) fn compile_pattern(
    query: &str,
    options: FindOptions,
) -> Result<Option<Regex>, regex::Error> {
    if query.is_empty() {
        return Ok(None);
    }
    RegexBuilder::new(&build_pattern(query, options))
        .case_insensitive(!options.case_sensitive)
        .multi_line(true)
        .build()
        .map(Some)
}

#[derive(Clone, Debug)]
pub struct ReplaceRule {
    regex: Regex,
    expand: bool,
}

impl ReplaceRule {
    pub fn compile(query: &str, options: FindOptions) -> Result<Option<Self>, regex::Error> {
        compile_pattern(query, options).map(|regex| {
            regex.map(|regex| Self {
                regex,
                expand: options.regex,
            })
        })
    }

    pub fn replace(&self, text: &str, replacement: &str) -> Option<(String, usize)> {
        let count = self.regex.find_iter(text).count();
        if count == 0 {
            return None;
        }
        let next = if self.expand {
            self.regex.replace_all(text, replacement).into_owned()
        } else {
            self.regex
                .replace_all(text, regex::NoExpand(replacement))
                .into_owned()
        };
        Some((next, count))
    }

    fn replace_in(
        &self,
        text: &str,
        bounds: Range<usize>,
        replacement: &str,
    ) -> Option<(String, usize)> {
        let end = floor_boundary(text, bounds.end.min(text.len()));
        let start = floor_boundary(text, bounds.start.min(text.len())).min(end);
        let mut next = String::with_capacity(text.len());
        let mut cursor = 0usize;
        let mut count = 0usize;
        for captures in self.regex.captures_iter(text) {
            let Some(matched) = captures.get(0) else {
                continue;
            };
            if matched.start() < start || matched.end() > end {
                continue;
            }
            next.push_str(&text[cursor..matched.start()]);
            if self.expand {
                captures.expand(replacement, &mut next);
            } else {
                next.push_str(replacement);
            }
            cursor = matched.end();
            count += 1;
        }
        if count == 0 {
            return None;
        }
        next.push_str(&text[cursor..]);
        Some((next, count))
    }
}

fn floor_boundary(text: &str, mut byte: usize) -> usize {
    while byte > 0 && !text.is_char_boundary(byte) {
        byte -= 1;
    }
    byte
}

pub fn find_ranges(text: &str, query: &str, options: FindOptions) -> Vec<Range<usize>> {
    let Ok(Some(regex)) = compile_pattern(query, options) else {
        return Vec::new();
    };
    regex
        .find_iter(text)
        .map(|matched| matched.range())
        .collect()
}

pub fn find_ranges_in(
    text: &str,
    bounds: Range<usize>,
    query: &str,
    options: FindOptions,
) -> Vec<Range<usize>> {
    let end = floor_boundary(text, bounds.end.min(text.len()));
    let start = floor_boundary(text, bounds.start.min(text.len())).min(end);
    find_ranges(text, query, options)
        .into_iter()
        .filter(|range| range.start >= start && range.end <= end)
        .collect()
}

pub fn replace_all(text: &str, query: &str, replacement: &str, options: FindOptions) -> String {
    let Ok(Some(rule)) = ReplaceRule::compile(query, options) else {
        return text.to_owned();
    };
    rule.replace(text, replacement)
        .map_or_else(|| text.to_owned(), |(next, _)| next)
}

pub fn replace_all_in(
    text: &str,
    bounds: Range<usize>,
    query: &str,
    replacement: &str,
    options: FindOptions,
) -> Option<(String, usize)> {
    let rule = ReplaceRule::compile(query, options).ok().flatten()?;
    rule.replace_in(text, bounds, replacement)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_search_is_case_insensitive_by_default() {
        assert_eq!(
            find_ranges("One one ONE", "one", FindOptions::default()),
            [0..3, 4..7, 8..11]
        );
    }

    #[test]
    fn whole_word_and_case_options_narrow_matches() {
        let options = FindOptions {
            case_sensitive: true,
            whole_word: true,
            regex: false,
        };
        assert_eq!(
            find_ranges("one stone One one", "one", options),
            [0..3, 14..17]
        );
    }

    #[test]
    fn regex_captures_expand_only_in_regex_mode() {
        let regex_options = FindOptions {
            regex: true,
            ..FindOptions::default()
        };
        assert_eq!(
            replace_all("item-12 item-34", r"item-(\d+)", "id:$1", regex_options),
            "id:12 id:34"
        );
        assert_eq!(
            replace_all("a.b", ".", "$1", FindOptions::default()),
            "a$1b"
        );
    }

    #[test]
    fn replace_rule_reports_match_counts_and_preserves_identical_text_as_changed() {
        let rule = ReplaceRule::compile("foo", FindOptions::default())
            .unwrap()
            .unwrap();
        assert_eq!(rule.replace("no hits", "bar"), None);
        assert_eq!(
            rule.replace("foo FOO foo", "bar"),
            Some(("bar bar bar".to_owned(), 3))
        );
        assert_eq!(rule.replace("foo", "foo"), Some(("foo".to_owned(), 1)));
    }

    #[test]
    fn invalid_regex_has_no_matches_and_leaves_text_alone() {
        let options = FindOptions {
            regex: true,
            ..FindOptions::default()
        };
        assert!(find_ranges("abc", "(", options).is_empty());
        assert_eq!(replace_all("abc", "(", "x", options), "abc");
    }

    #[test]
    fn scoped_search_only_returns_matches_fully_inside_bounds() {
        let text = "one foo two foo three foo";
        let start = text.find("two").expect("two");
        let end = text.len();
        let options = FindOptions {
            whole_word: true,
            ..FindOptions::default()
        };
        assert_eq!(
            find_ranges_in(text, start..end, "foo", options),
            [12..15, 22..25]
        );
        assert!(find_ranges_in(text, 13..14, "foo", options).is_empty());
        assert_eq!(
            find_ranges_in(text, start..end, "foo", FindOptions::default()),
            [12..15, 22..25]
        );
    }

    #[test]
    fn scoped_search_preserves_whole_word_semantics_at_the_selection_edge() {
        let text = "foobar foo foobar";
        let options = FindOptions {
            whole_word: true,
            ..FindOptions::default()
        };
        assert_eq!(find_ranges_in(text, 3..11, "foo", options), vec![7..10]);
        assert!(find_ranges_in(text, 1..9, "foo", options).is_empty());
    }

    #[test]
    fn scoped_replacement_updates_only_the_selected_slice() {
        let text = "x a x a x";
        let options = FindOptions::default();
        assert_eq!(
            replace_all_in(text, 3..9, "x", "yy", options),
            Some(("x a yy a yy".to_owned(), 2))
        );
        let regex = FindOptions {
            regex: true,
            ..FindOptions::default()
        };
        let text = "a item-12 b item-34 c";
        assert_eq!(
            replace_all_in(text, 1..text.len() - 1, r"item-(\d+)", "id:$1", regex),
            Some(("a id:12 b id:34 c".to_owned(), 2))
        );
        assert_eq!(replace_all_in(text, 0..1, "item", "x", options), None);
    }

    #[test]
    fn full_bounds_scoped_replacement_matches_replace_all_for_edge_patterns() {
        for (text, query, replacement, options) in [
            (
                "aaa bbb",
                "a*",
                "X",
                FindOptions {
                    regex: true,
                    ..FindOptions::default()
                },
            ),
            (
                "one\ntwo\nthree",
                "^",
                ">",
                FindOptions {
                    regex: true,
                    ..FindOptions::default()
                },
            ),
            (
                "foo foo_bar foo",
                "foo",
                "x",
                FindOptions {
                    whole_word: true,
                    ..FindOptions::default()
                },
            ),
            (
                "Item-1 item-2",
                r"item-(\d+)",
                "id:$1",
                FindOptions {
                    regex: true,
                    ..FindOptions::default()
                },
            ),
        ] {
            let expected = ReplaceRule::compile(query, options)
                .unwrap()
                .unwrap()
                .replace(text, replacement);
            let scoped = replace_all_in(text, 0..text.len(), query, replacement, options);
            assert_eq!(scoped, expected, "query {query:?} on {text:?}");
        }
    }
}
