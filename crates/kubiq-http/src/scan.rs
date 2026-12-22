//! Where the blocks of a YAML file are, by line and column. Only block style is walked: a value on
//! the line of its key is one piece, whatever it is.

/// What a line is to the block structure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Blank,
    Comment,
    /// A key or a `-` of a block, with its indentation.
    Code(usize),
    /// Part of a scalar or a flow value that started on an earlier line.
    Inside,
}

#[derive(Clone, Copy)]
enum State {
    Normal,
    Literal { parent: usize },
    Quote(char),
    Flow { depth: i32, quote: Option<char> },
}

pub(crate) fn classify(lines: &[&str]) -> Vec<Kind> {
    let mut state = State::Normal;
    lines
        .iter()
        .map(|line| {
            let indent = line.len() - line.trim_start_matches(' ').len();
            let trimmed = line.trim();
            match state {
                State::Literal { parent } => {
                    if trimmed.is_empty() {
                        return Kind::Blank;
                    }
                    if indent > parent {
                        return Kind::Inside;
                    }
                    state = State::Normal;
                }
                State::Quote(quote) => {
                    if closes(line, quote).is_some() {
                        state = State::Normal;
                    }
                    return Kind::Inside;
                }
                State::Flow { depth, quote } => {
                    let (depth, quote) = flow(line, depth, quote);
                    state = if depth > 0 {
                        State::Flow { depth, quote }
                    } else {
                        State::Normal
                    };
                    return Kind::Inside;
                }
                State::Normal => {}
            }
            if trimmed.is_empty() {
                return Kind::Blank;
            }
            if trimmed.starts_with('#') || trimmed == "---" || trimmed == "..." {
                return Kind::Comment;
            }
            state = opens(line);
            Kind::Code(indent)
        })
        .collect()
}

/// The state a line of code leaves open.
fn opens(line: &str) -> State {
    let mut col = line.len() - line.trim_start_matches(' ').len();
    let mut parent = col;
    while let Some(next) = dash(line, col) {
        parent = col;
        col = next;
    }
    if let Some((_, after)) = key(line, col) {
        parent = col;
        col = after;
    }
    let value = untagged(&line[col..]);
    match value.chars().next() {
        Some('|' | '>') => State::Literal { parent },
        Some(quote @ ('"' | '\'')) if closes(&value[1..], quote).is_none() => State::Quote(quote),
        Some('[' | '{') => match flow(value, 0, None) {
            (depth, quote) if depth > 0 => State::Flow { depth, quote },
            _ => State::Normal,
        },
        _ => State::Normal,
    }
}

/// A value without the tag and the anchor before it.
fn untagged(value: &str) -> &str {
    let mut value = value.trim_start();
    while value.starts_with(['!', '&']) {
        value = value
            .split_once(' ')
            .map_or("", |(_, rest)| rest.trim_start());
    }
    value
}

/// The byte after the closing quote.
fn closes(text: &str, quote: char) -> Option<usize> {
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        if quote == '"' && c == '\\' {
            chars.next();
        } else if c == quote {
            if quote == '\'' && chars.peek().is_some_and(|(_, next)| *next == '\'') {
                chars.next();
            } else {
                return Some(at + 1);
            }
        }
    }
    None
}

fn flow(text: &str, mut depth: i32, mut quote: Option<char>) -> (i32, Option<char>) {
    let mut chars = text.chars();
    let mut last = ' ';
    while let Some(c) = chars.next() {
        match quote {
            Some('"') if c == '\\' => {
                chars.next();
            }
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None => match c {
                '"' | '\'' if " [{,:".contains(last) => quote = Some(c),
                '[' | '{' => depth += 1,
                ']' | '}' => depth -= 1,
                '#' if last == ' ' => break,
                _ => {}
            },
        }
        last = c;
    }
    (depth, quote)
}

/// For a `- ` at `col`, the column of what follows it.
pub(crate) fn dash(line: &str, col: usize) -> Option<usize> {
    let rest = line.get(col..)?.strip_prefix('-')?;
    if rest.is_empty() {
        return Some(col + 1);
    }
    rest.starts_with(' ')
        .then(|| line.len() - rest.trim_start_matches(' ').len())
}

/// For a `key:` at `col`, the key and the column after the colon.
pub(crate) fn key(line: &str, col: usize) -> Option<(String, usize)> {
    let rest = line.get(col..)?;
    let first = rest.chars().next()?;
    let colon = if first == '"' || first == '\'' {
        let end = 1 + closes(&rest[1..], first)?;
        let after = &rest[end..];
        let gap = after.len() - after.trim_start_matches(' ').len();
        after[gap..].starts_with(':').then_some(end + gap)?
    } else {
        if "[{#&*|>".contains(first) || dash(line, col).is_some() {
            return None;
        }
        rest.char_indices()
            .find(|(at, c)| {
                *c == ':'
                    && rest[at + 1..]
                        .chars()
                        .next()
                        .is_none_or(|next| next == ' ' || next == '\t')
            })
            .map(|(at, _)| at)?
    };
    let name = serde_yaml::from_str::<String>(rest[..colon].trim_end())
        .unwrap_or_else(|_| rest[..colon].trim_end().to_string());
    Some((name, col + colon + 1))
}

/// The comment at the end of a line of code, with the spaces before it.
pub(crate) fn trailing_comment(line: &str, from: usize) -> Option<&str> {
    let rest = line.get(from..)?;
    let value = untagged(rest);
    let lead = rest.len() - value.len();
    let hash = match value.chars().next() {
        Some(quote @ ('"' | '\'')) => {
            let search = lead + 1 + closes(&value[1..], quote)?;
            search + rest[search..].find(" #")?
        }
        Some('#') => lead,
        // A ` #` before the end of a flow value is text in one of its quotes.
        Some('[' | '{') => value
            .match_indices(" #")
            .find(|(at, _)| flow(&value[..*at], 0, None).0 == 0)
            .map(|(at, _)| lead + at)?,
        _ => lead + value.find(" #")?,
    };
    let start = rest[..hash].trim_end().len();
    Some(&rest[start..])
}

/// One entry of a block mapping, or one item of a block sequence.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    /// Empty for an item.
    pub name: String,
    /// The first line.
    pub start: usize,
    /// One past the last line that belongs to it. Blank lines and comments after it do not.
    pub end: usize,
    /// The column of the key or of the dash.
    pub col: usize,
    /// The column after `key:` or `- `.
    pub value: usize,
}

/// The block of code under or at a position.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Block {
    pub start: usize,
    pub col: usize,
    pub end: usize,
}

pub(crate) struct Lines<'a> {
    pub text: Vec<&'a str>,
    pub kinds: Vec<Kind>,
}

impl Lines<'_> {
    /// Where the next entry of a block at `col` can start.
    fn starts_entry(&self, at: usize, col: usize, sequence: bool) -> bool {
        self.kinds[at] == Kind::Code(col)
            && if sequence {
                dash(self.text[at], col).is_some()
            } else {
                key(self.text[at], col).is_some()
            }
    }

    /// The entries of a mapping or the items of a sequence. `None` when the block is not laid out
    /// as one.
    pub fn entries(&self, block: Block, sequence: bool) -> Option<Vec<Entry>> {
        let Block { start, col, end } = block;
        let mut starts = vec![start];
        for at in start + 1..end {
            match self.kinds[at] {
                Kind::Code(indent) if indent < col => return None,
                Kind::Code(indent) if indent == col => {
                    if self.starts_entry(at, col, sequence) {
                        starts.push(at);
                    } else if sequence || dash(self.text[at], col).is_none() {
                        // A sequence that is not indented belongs to the key above it.
                        return None;
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for (i, &first) in starts.iter().enumerate() {
            let line = self.text[first];
            let (name, value) = if sequence {
                (String::new(), dash(line, col)?)
            } else {
                key(line, col)?
            };
            let next = starts.get(i + 1).copied().unwrap_or(end);
            out.push(Entry {
                name,
                start: first,
                end: self.trim(first, next),
                col,
                value,
            });
        }
        Some(out)
    }

    /// Drop the blank lines and comments at the end of a range.
    pub fn trim(&self, start: usize, mut end: usize) -> usize {
        while end > start + 1 && matches!(self.kinds[end - 1], Kind::Blank | Kind::Comment) {
            end -= 1;
        }
        end
    }

    /// The block that is the value of `entry`, with whether it is a sequence.
    pub fn value_block(&self, entry: &Entry) -> Option<(Block, bool)> {
        let line = self.text[entry.start];
        let rest = line.get(entry.value..).unwrap_or("").trim_start();
        let item = entry.name.is_empty() && dash(line, entry.col).is_some();
        if !rest.is_empty() && !rest.starts_with('#') {
            // `- key: value` starts a mapping on the dash line.
            if item && key(line, entry.value).is_some() {
                let block = Block {
                    start: entry.start,
                    col: entry.value,
                    end: entry.end,
                };
                return Some((block, false));
            }
            return None;
        }
        let first =
            (entry.start + 1..entry.end).find(|&at| matches!(self.kinds[at], Kind::Code(_)))?;
        let Kind::Code(col) = self.kinds[first] else {
            return None;
        };
        let block = Block {
            start: first,
            col,
            end: entry.end,
        };
        Some((block, dash(self.text[first], col).is_some()))
    }
}
