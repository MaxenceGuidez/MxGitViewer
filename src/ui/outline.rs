//! Shape of a text that is being edited: what folds, the guides of its indentation, and the brackets that go together.

use super::highlight::{Highlighter, Syntax};
use gpui_component::input::{FoldRange, Rope, RopeExt as _};
use std::cmp::Reverse;
use std::ops::Range;

/// A pair of brackets is not looked for further than that.
const MAX_ROWS: usize = 5_000;

/// Vertical line under the first letter of a block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guide {
    pub rows: Range<usize>,
    pub column: usize,
}

/// Lines that can be put on a single one. Places are bytes of their line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fold {
    pub start: usize,
    pub end: usize,
    /// What ends the first line and belongs to the block, such as its bracket.
    pub open: Option<usize>,
    /// What stays of the last line, and how much of it belongs to the block.
    pub tail: Option<(usize, usize)>,
}

#[derive(Default)]
pub struct Outline {
    /// In order, one for each first line.
    pub folds: Vec<Fold>,
    pub guides: Vec<Guide>,
}

/// Two brackets that go together, by their place in the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pair {
    pub open: usize,
    pub close: usize,
    /// Between the lines of the brackets.
    pub guide: Guide,
}

/// Column of the first letter of a line, unless it is blank.
pub fn indentation(line: impl Iterator<Item = char>, tab: usize) -> Option<usize> {
    let mut column: usize = 0;
    for letter in line {
        match letter {
            '\t' => column = (column / tab + 1) * tab,
            '\r' | '\n' => return None,
            _ if letter.is_whitespace() => column += 1,
            _ => return Some(column),
        }
    }
    None
}

fn closing(bracket: u8) -> Option<u8> {
    match bracket {
        b'(' => Some(b')'),
        b'[' => Some(b']'),
        b'{' => Some(b'}'),
        _ => None,
    }
}

fn opening(bracket: u8) -> Option<u8> {
    match bracket {
        b')' => Some(b'('),
        b']' => Some(b'['),
        b'}' => Some(b'{'),
        _ => None,
    }
}

impl Outline {
    pub fn read(text: &str, syntax: Syntax, tab: usize) -> Self {
        let mut highlighter: Highlighter = Highlighter::new(syntax);
        let mut folds: Vec<Fold> = Vec::new();
        let mut guides: Vec<Guide> = Vec::new();
        // each one with its row, and its place when it ends its line
        let mut brackets: Vec<(u8, usize, Option<usize>)> = Vec::new();
        let mut comment: (usize, Option<usize>) = (0, None);
        let mut titles: Vec<(usize, usize)> = Vec::new();
        let mut fence: Option<(usize, &str)> = None;
        // column and row of the lines that the next ones can be inside of
        let mut levels: Vec<(usize, usize)> = Vec::new();
        // last line that is not blank
        let mut filled: usize = 0;
        let folds_by_indentation: bool = matches!(syntax, Syntax::Hash | Syntax::Markup);
        let mut fold = |start: usize, end: usize, open: Option<usize>, tail: Option<(usize, usize)>| {
            if end > start {
                folds.push(Fold { start, end, open, tail });
            }
        };
        // `end` is the line that ends the block, with the place of its first letter
        let mut close = |(column, start): (usize, usize), end: Option<(usize, usize)>, filled: usize| {
            if filled <= start { return None; }
            guides.push(Guide { rows: start + 1..end.map_or(filled + 1, |(row, _)| row), column });
            let tail: Option<(usize, usize)> = end.map(|(_, place)| (place, 0));
            folds_by_indentation.then(|| (start, end.map_or(filled, |(row, _)| row), tail))
        };
        for (row, line) in text.split('\n').enumerate() {
            let was_in_comment: bool = highlighter.is_in_block();
            let first: usize = line.len() - line.trim_start().len();
            let length: usize = line.trim_end().len();
            if !syntax.is_prose() {
                highlighter.brackets(line, |place, bracket| match opening(bracket) {
                    None => brackets.push((bracket, row, (place + 1 == length).then_some(place))),
                    Some(opened) => {
                        let Some(index) = brackets.iter().rposition(|(bracket, ..)| *bracket == opened) else { return };
                        let (_, start, open) = brackets[index];
                        fold(start, row, open, Some((place, 1)));
                        brackets.truncate(index);
                    }
                });
            }
            let (comment_start, comment_end): (&str, &str) = syntax.block_comment();
            match (was_in_comment, highlighter.is_in_block()) {
                (false, true) => comment = (row, line.rfind(comment_start)),
                (true, false) => {
                    let tail = line.find(comment_end).map(|place| (place, comment_end.len()));
                    fold(comment.0, row, comment.1, tail);
                }
                _ => {}
            }
            if syntax == Syntax::Markdown {
                let line: &str = line.trim();
                let mark: &str = &line[..line.len() - line.trim_start_matches(['`', '~']).len()];
                let level: usize = line.len() - line.trim_start_matches('#').len();
                match fence {
                    Some((start, open)) if line == mark && mark.starts_with(open) => {
                        fold(start, row, None, Some((first, mark.len())));
                        fence = None;
                    }
                    Some(_) => {}
                    None if mark.starts_with("```") || mark.starts_with("~~~") => fence = Some((row, mark)),
                    None if (1..=6).contains(&level) && line[level..].starts_with(' ') => {
                        while let Some((_, start)) = titles.pop_if(|title| title.0 >= level) {
                            if filled > start {
                                fold(start, row - 1, None, None);
                            }
                        }
                        titles.push((level, row));
                    }
                    None => {}
                }
            }
            let Some(column) = indentation(line.chars(), tab) else { continue };
            if was_in_comment {
                // aligned with nothing, so it goes along with its first line
                if let Some(level) = levels.last_mut() {
                    level.1 = row;
                }
                filled = row;
                continue;
            }
            let is_end: bool = line[first..].starts_with([')', ']', '}']) || line[first..].starts_with("</");
            while let Some(level) = levels.pop_if(|level| level.0 >= column) {
                if let Some((start, end, tail)) = close(level, (is_end && level.0 == column).then_some((row, first)), filled) {
                    fold(start, end, None, tail);
                }
            }
            levels.push((column, row));
            filled = row;
        }
        while let Some(level) = levels.pop() {
            if let Some((start, end, tail)) = close(level, None, filled) {
                fold(start, end, None, tail);
            }
        }
        for (_, start) in titles {
            if filled > start {
                fold(start, filled, None, None);
            }
        }
        // only the largest block of a line folds, or the innermost of the ones that end together
        folds.sort_by_key(|fold| (fold.start, Reverse(fold.end)));
        folds.dedup_by_key(|fold| fold.start);
        guides.retain(|guide| guide.column > 0);
        Self { folds, guides }
    }

    /// Blocks as the editor takes them: the line that ends a range stays visible.
    pub fn ranges(&self) -> Vec<FoldRange> {
        self.folds.iter().map(|fold| FoldRange::new(fold.start, fold.end + 1)).collect()
    }

    pub fn fold_at(&self, row: usize) -> Option<&Fold> {
        self.folds.binary_search_by_key(&row, |fold| fold.start).ok().map(|index| &self.folds[index])
    }
}

/// Text of an editor, as its colors and its brackets need it.
pub struct Lexer {
    pub syntax: Syntax,
    pub text: Rope,
    pub tab: usize,
    pub outline: Outline,
    /// First lines of the blocks that are folded, in order.
    pub folded: Vec<usize>,
    /// Whether each line starts inside of a comment, as far as it was needed.
    starts: Vec<bool>,
}

impl Lexer {
    pub fn new(syntax: Syntax, tab: usize) -> Self {
        Self { syntax, text: Rope::new(), tab, outline: Outline::default(), folded: Vec::new(), starts: vec![false] }
    }

    /// Takes a text that is the same as before down to `row`.
    pub fn set_text(&mut self, text: &Rope, row: usize) {
        self.text = text.clone();
        self.starts.truncate(row + 1);
    }

    pub fn highlighter_at(&mut self, row: usize) -> Highlighter {
        if !self.syntax.has_blocks() { return Highlighter::new(self.syntax); }
        while self.starts.len() <= row {
            let above: usize = self.starts.len() - 1;
            let mut highlighter: Highlighter = Highlighter::resume(self.syntax, self.starts[above]);
            highlighter.skip(&self.text.slice_line(above).to_string());
            self.starts.push(highlighter.is_in_block());
        }
        Highlighter::resume(self.syntax, self.starts[row])
    }

    /// Brackets of a line, out of its texts and comments.
    fn brackets(&mut self, row: usize) -> Vec<(usize, u8)> {
        let start: usize = self.text.line_start_offset(row);
        let mut brackets: Vec<(usize, u8)> = Vec::new();
        let line: String = self.text.slice_line(row).to_string();
        self.highlighter_at(row).brackets(&line, |place, bracket| brackets.push((start + place, bracket)));
        brackets
    }

    /// Brackets that go with the one that is selected, or that the cursor touches.
    pub fn pair_at(&mut self, selection: &Range<usize>) -> Option<Pair> {
        let places: [Option<usize>; 2] = match selection.len() {
            0 => [Some(selection.start), selection.start.checked_sub(1)],
            1 => [Some(selection.start), None],
            _ => return None,
        };
        places.into_iter().flatten().find_map(|place| self.pair_of(place))
    }

    fn pair_of(&mut self, place: usize) -> Option<Pair> {
        if place >= self.text.len() { return None; }
        let bracket: u8 = self.text.byte(place);
        let is_open: bool = closing(bracket).is_some();
        let other: u8 = closing(bracket).or_else(|| opening(bracket))?;
        let row: usize = self.text.offset_to_point(place).row;
        let line: Vec<(usize, u8)> = self.brackets(row);
        line.iter().find(|(start, _)| *start == place)?;
        let mut depth: usize = 0;
        let mut finds = |(at, found): (usize, u8)| {
            depth = match found {
                _ if found == bracket => depth + 1,
                _ if found == other => depth - 1,
                _ => return None,
            };
            (depth == 0).then_some(at)
        };
        let (found, other_row): (usize, usize) = if is_open {
            let rows: Range<usize> = row..self.text.lines_len().min(row + MAX_ROWS);
            rows.into_iter().find_map(|row| {
                let line: Vec<(usize, u8)> = self.brackets(row);
                line.into_iter().filter(|(at, _)| *at >= place).find_map(&mut finds).map(|at| (at, row))
            })?
        } else {
            let rows: Range<usize> = row.saturating_sub(MAX_ROWS)..row + 1;
            rows.rev().find_map(|row| {
                let line: Vec<(usize, u8)> = self.brackets(row);
                line.into_iter().rev().filter(|(at, _)| *at <= place).find_map(&mut finds).map(|at| (at, row))
            })?
        };
        let (first, last): (usize, usize) = (row.min(other_row), row.max(other_row));
        let column = |row: usize| indentation(self.text.slice_line(row).chars(), self.tab).unwrap_or_default();
        Some(Pair {
            open: place.min(found),
            close: place.max(found),
            guide: Guide { rows: (first + 1).min(last)..last, column: column(first).min(column(last)) },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline(text: &str, syntax: Syntax) -> (Vec<(usize, usize)>, Vec<(Range<usize>, usize)>) {
        let outline: Outline = Outline::read(text, syntax, 4);
        let folds = outline.folds.iter().map(|fold| (fold.start, fold.end)).collect();
        (folds, outline.guides.iter().map(|guide| (guide.rows.clone(), guide.column)).collect())
    }

    #[test]
    fn brackets_fold_and_indentation_has_guides() {
        let text: &str = "impl A {\n    /**\n     * a {\n     */\n    fn b(&self) {\n        c(\"}\");\n\n        d();\n\n    }\n}\n";
        let (folds, guides) = outline(text, Syntax::CLike);
        assert_eq!(folds, [(0, 10), (1, 3), (4, 9)]);
        assert_eq!(guides, [(5..9, 4)]);
    }

    #[test]
    fn indentation_folds_without_brackets() {
        let text: &str = "class A:\n    def b(self):\n        c()\n        d()\n\n    def e(self):\n        f()\n        g()";
        let (folds, guides) = outline(text, Syntax::Hash);
        assert_eq!(folds, [(0, 7), (1, 3), (5, 7)]);
        assert_eq!(guides, [(2..4, 4), (6..8, 4)]);
    }

    #[test]
    fn titles_and_fences_fold() {
        let text: &str = "# A\n\ntext\n```sh\n# no\n```\n## B\nb\n\n# C\n\n# D\nd\n";
        assert_eq!(outline(text, Syntax::Markdown).0, [(0, 8), (3, 5), (6, 8), (11, 12)]);
    }

    #[test]
    fn a_folded_block_keeps_its_ends() {
        let folds = |text: &str, syntax: Syntax| Outline::read(text, syntax, 4).folds;
        let fold = |open: Option<usize>, tail: Option<(usize, usize)>| [Fold { start: 0, end: 2, open, tail }];
        assert_eq!(folds("on(() => {\n  a\n}); // b", Syntax::CLike), fold(Some(9), Some((0, 1))));
        assert_eq!(folds("on(a,\n  b,\n  c)", Syntax::CLike), fold(None, Some((3, 1))));
        assert_eq!(folds("/**\n * a\n */", Syntax::CLike), fold(Some(0), Some((1, 2))));
        assert_eq!(folds("<a>\n  b\n</a>", Syntax::Markup), fold(None, Some((0, 0))));
        assert_eq!(folds("if a:\n  b\n  c\nd", Syntax::Hash), fold(None, None));
    }

    #[test]
    fn odd_texts_do_not_break() {
        for text in ["", "\n", "}", "((", "\t\t}\n\t{", "é {\n é\n  é }", "/*", "\r\n  a\r\n"] {
            for syntax in [Syntax::Plain, Syntax::Markdown, Syntax::CLike, Syntax::Hash, Syntax::Markup] {
                let _ = outline(text, syntax);
            }
        }
    }

    #[test]
    fn brackets_go_together_out_of_texts() {
        let text: &str = "fn é(a: [u8; 2]) {\n    \"}\"; /* } */ {\n    }\n    // }\n}\n";
        let mut lexer: Lexer = Lexer::new(Syntax::CLike, 4);
        lexer.set_text(&Rope::from(text), 0);
        let place = |bracket: &str, rank: usize| text.match_indices(bracket).nth(rank).unwrap().0;
        let mut pair = |selection: Range<usize>| lexer.pair_at(&selection).map(|pair| (pair.open, pair.close, pair.guide.rows));
        let (first, last): (usize, usize) = (place("{", 0), text.len() - 2);
        assert_eq!(pair(first..first), Some((first, last, 1..4)));
        assert_eq!(pair(first..first + 1), Some((first, last, 1..4)));
        assert_eq!(pair(last + 1..last + 1), Some((first, last, 1..4)));
        assert_eq!(pair(place("[", 0)..place("[", 0)), Some((place("[", 0), place("]", 0), 0..0)));
        let inner: usize = place("{", 1);
        assert_eq!(pair(inner..inner), Some((inner, place("}", 2), 2..2)));
        // in a text, in a comment, nothing there, and a longer selection
        assert_eq!(pair(place("}", 0)..place("}", 0) + 1), None);
        assert_eq!(pair(place("}", 3)..place("}", 3) + 1), None);
        assert_eq!(pair(0..0), None);
        assert_eq!(pair(first - 1..first + 1), None);
    }
}
