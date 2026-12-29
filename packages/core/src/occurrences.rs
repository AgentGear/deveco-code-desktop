use std::ops::Range;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextOccurrences {
    pub seed: Range<usize>,
    pub ranges: Vec<Range<usize>>,
    pub truncated: bool,
}

pub fn find_text_occurrences(
    text: &str,
    anchor: usize,
    focus: usize,
    limit: usize,
) -> Option<TextOccurrences> {
    if limit == 0 {
        return None;
    }
    let anchor = clamp_boundary(text, anchor);
    let focus = clamp_boundary(text, focus);
    let start = anchor.min(focus);
    let end = anchor.max(focus);
    let (seed, word_seed) = if start < end {
        let seed = start..end;
        let word_seed = word_range_at(text, seed.start).is_some_and(|word| word == seed);
        (seed, word_seed)
    } else {
        (word_range_at(text, start)?, true)
    };
    let needle = &text[seed.clone()];
    if needle.trim().is_empty() {
        return None;
    }

    let mut ranges = vec![seed.clone()];
    let mut truncated = false;
    for (offset, _) in text.match_indices(needle) {
        let range = offset..offset + needle.len();
        if range == seed {
            continue;
        }
        if word_seed && !is_word_bounded(text, &range) {
            continue;
        }
        if ranges.len() >= limit {
            truncated = true;
            break;
        }
        ranges.push(range);
    }
    ranges.sort_unstable_by_key(|range| range.start);
    Some(TextOccurrences {
        seed,
        ranges,
        truncated,
    })
}

pub(crate) fn word_range_at(text: &str, caret: usize) -> Option<Range<usize>> {
    let has_word_after = text[caret..].chars().next().is_some_and(is_word_char);
    let has_word_before = text[..caret].chars().next_back().is_some_and(is_word_char);
    if !has_word_after && !has_word_before {
        return None;
    }

    let start = text[..caret]
        .char_indices()
        .rev()
        .take_while(|(_, character)| is_word_char(*character))
        .last()
        .map_or(caret, |(index, _)| index);
    let end = text[caret..]
        .char_indices()
        .take_while(|(_, character)| is_word_char(*character))
        .last()
        .map_or(caret, |(index, character)| {
            caret + index + character.len_utf8()
        });
    (start < end).then_some(start..end)
}

fn is_word_char(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '_' | '$')
}

fn is_word_bounded(text: &str, range: &Range<usize>) -> bool {
    let before = text[..range.start].chars().next_back();
    let after = text[range.end..].chars().next();
    !before.is_some_and(is_word_char) && !after.is_some_and(is_word_char)
}

fn clamp_boundary(text: &str, mut offset: usize) -> usize {
    offset = offset.min(text.len());
    while offset > 0 && !text.is_char_boundary(offset) {
        offset -= 1;
    }
    offset
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_exact_non_overlapping_occurrences_from_the_word_under_the_caret() {
        let source = "aaaa x aaaa";
        let found = find_text_occurrences(source, 1, 1, 16).expect("word occurrences");
        assert_eq!(found.seed, 0..4);
        assert_eq!(found.ranges, vec![0..4, 7..11]);
        assert!(!found.truncated);

        let source = "alpha beta alpha beta";
        let found = find_text_occurrences(source, 10, 10, 16).expect("word before caret");
        assert_eq!(found.seed, 6..10);
        assert_eq!(found.ranges, vec![6..10, 17..21]);
    }

    #[test]
    fn supports_unicode_selections_reversed_ranges_and_utf8_boundaries() {
        let source = "fn 名称() { 名称 += 名称 }";
        let first = source.find("名称").expect("first name");
        let found = find_text_occurrences(source, first + "名称".len(), first, 16)
            .expect("unicode occurrences");
        assert_eq!(found.seed, first..first + "名称".len());
        assert_eq!(found.ranges.len(), 3);
        assert!(
            found
                .ranges
                .iter()
                .all(|range| &source[range.clone()] == "名称")
        );

        let clamped = find_text_occurrences("a 中 a 中", 3, 3, 16).expect("clamped caret");
        assert_eq!(clamped.seed, 2..5);
        assert_eq!(clamped.ranges, vec![2..5, 8..11]);
    }

    #[test]
    fn ignores_whitespace_and_supports_literal_phrases_and_punctuation() {
        assert_eq!(find_text_occurrences("   foo", 1, 1, 16), None);
        assert_eq!(find_text_occurrences("foo   bar", 3, 6, 16), None);

        let source = "call(foo, bar); call(foo, bar);";
        let phrase = source.find("foo, bar").expect("phrase");
        let found = find_text_occurrences(source, phrase, phrase + 8, 16).expect("phrase matches");
        assert_eq!(found.ranges.len(), 2);
        assert!(
            found
                .ranges
                .iter()
                .all(|range| &source[range.clone()] == "foo, bar")
        );

        let operator = source.find('(').expect("operator");
        let found = find_text_occurrences(source, operator, operator + 1, 16).expect("operator");
        assert_eq!(found.ranges.len(), 2);
    }

    #[test]
    fn keeps_the_seed_within_the_limit_and_reports_truncation() {
        let source = "foo foo foo foo";
        let third = source.find("foo").expect("first") + 8;
        let found = find_text_occurrences(source, third, third + 3, 2).expect("limited matches");
        assert_eq!(found.seed, 8..11);
        assert_eq!(found.ranges, vec![0..3, 8..11]);
        assert!(found.truncated);

        let exact = find_text_occurrences(source, 0, 3, 4).expect("all matches");
        assert_eq!(exact.ranges.len(), 4);
        assert!(!exact.truncated);
        assert_eq!(find_text_occurrences(source, 0, 3, 0), None);
    }

    #[test]
    fn handles_word_delimiters_javascript_identifiers_and_out_of_bounds_offsets() {
        assert_eq!(find_text_occurrences("foo.", 4, 4, 16), None);
        let before_dot = find_text_occurrences("foo.", 3, 3, 16).expect("word before dot");
        assert_eq!(before_dot.seed, 0..3);

        let source = "$value value_ $value";
        let found = find_text_occurrences(source, 2, 2, 16).expect("dollar identifier");
        assert_eq!(found.seed, 0..6);
        assert_eq!(found.ranges, vec![0..6, 14..20]);

        let found = find_text_occurrences("alpha beta alpha", usize::MAX, usize::MAX, 16);
        let found = found.expect("out of bounds caret");
        assert_eq!(found.seed, 11..16);
    }

    #[test]
    fn caret_word_occurrences_require_identifier_boundaries() {
        let source = "foo foobar barfoo foo_bar $foo foo. (foo)";
        let found = find_text_occurrences(source, 1, 1, 32).expect("word occurrences");
        assert_eq!(found.seed, 0..3);
        assert_eq!(found.ranges, vec![0..3, 31..34, 37..40]);
        assert!(!found.truncated);

        let dollar = source.find("$foo").expect("dollar identifier");
        let found = find_text_occurrences(source, dollar + 1, dollar + 1, 32).expect("dollar word");
        assert_eq!(found.seed, dollar..dollar + 4);
        assert_eq!(found.ranges, vec![dollar..dollar + 4]);

        let unicode = "名称 名称Extra 名称";
        let found = find_text_occurrences(unicode, 1, 1, 32).expect("unicode word occurrences");
        let first_end = "名称".len();
        let last_start = unicode.rfind("名称").expect("last unicode name");
        assert_eq!(
            found.ranges,
            vec![0..first_end, last_start..last_start + first_end]
        );
    }

    #[test]
    fn full_word_selections_stay_bounded_while_partial_selections_stay_literal() {
        let source = "foobar foo";
        let partial = find_text_occurrences(source, 0, 3, 16).expect("partial selection");
        assert_eq!(partial.seed, 0..3);
        assert_eq!(partial.ranges, vec![0..3, 7..10]);

        let full = find_text_occurrences(source, 7, 10, 16).expect("full word selection");
        assert_eq!(full.seed, 7..10);
        assert_eq!(full.ranges, vec![7..10]);

        let reversed = find_text_occurrences(source, 10, 7, 16).expect("reversed word selection");
        assert_eq!(reversed.seed, 7..10);
        assert_eq!(reversed.ranges, vec![7..10]);
    }
}
