// SPDX-License-Identifier: GPL-3.0-or-later
//! What the cursor is on in a text of shell commands, and how to write a word so
//! that the shell takes it as it is.
//!
//! This reads a text only up to the cursor, and only as far as helping with it
//! needs: which command it is in, the words of that command, and what kind of word
//! is being written. Whether the text makes sense is bash's business.

/// The command at the cursor, as far as it has been written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Here {
    /// Its words, the name first, without what goes to `>` or comes from `<`. The
    /// last one is being written, and is empty after a space.
    pub words: Vec<Word>,
    pub place: Place,
    pub piece: Piece,
}

/// What the word at the cursor is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The name of a command.
    Command,
    /// Something a command is given.
    Argument,
    /// A file, after `>`, `<` or `NAME=`.
    File,
    /// The name of a variable, after `$` or `${`.
    Variable { braces: bool },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    /// Where it is in the text, in bytes.
    pub start: usize,
    pub end: usize,
    /// What the shell makes of it, without quotes and backslashes. Variables
    /// are still there.
    pub plain: String,
    /// Where it has a `=` or `:` that isn't quoted, in bytes from its start.
    breaks: Vec<usize>,
}

/// The part of the word that gets completed: what comes after the last `=` or
/// `:`, as in bash.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Piece {
    /// Where it is in the text, up to the cursor.
    pub start: usize,
    pub plain: String,
    pub quote: Quote,
    /// Where that quote was opened.
    quote_at: usize,
    /// What comes after its last slash, in the text and in `plain`.
    name: (usize, usize),
    /// Where there is something in it that only the shell can know the value of.
    unknown_at: Option<usize>,
}

/// The quote that is open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quote {
    None,
    Single,
    Double,
}

/// These come before a command, which is still to be named after them.
const BEFORE: &[&str] = &[
    "!", "{", "}", "do", "done", "elif", "else", "esac", "fi", "if", "then", "time", "until",
    "while",
];

/// Commands that run the one that is named after them, and their options that
/// have a word of their own.
const CARRIERS: &[(&str, &[&str])] = &[
    ("builtin", &[]),
    ("command", &[]),
    ("doas", &["-u", "-C"]),
    ("env", &["-u", "-C", "-S"]),
    ("exec", &["-a"]),
    ("ionice", &["-c", "-n"]),
    ("nice", &["-n"]),
    ("nohup", &[]),
    ("setsid", &[]),
    ("strace", &["-e", "-o", "-p", "-s"]),
    (
        "sudo",
        &["-u", "-g", "-h", "-p", "-C", "-D", "-R", "-T", "-U"],
    ),
    ("systemd-inhibit", &[]),
    ("timeout", &["-k", "-s"]),
    ("watch", &["-n"]),
    ("xargs", &["-a", "-d", "-E", "-I", "-L", "-n", "-P", "-s"]),
];

impl Here {
    /// What bash would have as `COMP_WORDS`: it splits at `=` and `:`, too. The
    /// last one is the current one.
    pub fn for_bash(&self, text: &str) -> Vec<String> {
        let mut words = Vec::new();
        for word in &self.words {
            let raw = &text[word.start..word.end];
            let mut from = 0;
            let mut breaks = word.breaks.iter().copied().peekable();
            while let Some(at) = breaks.next() {
                if at > from {
                    words.push(raw[from..at].to_string());
                }
                let mut end = at + 1;
                while breaks.next_if_eq(&end).is_some() {
                    end += 1;
                }
                words.push(raw[at..end].to_string());
                from = end;
            }
            if from < raw.len() || raw.is_empty() {
                words.push(raw[from..].to_string());
            }
        }
        words
    }

    /// The words from the command that is meant: `apt` in `sudo -u me apt install`.
    pub fn subject(&self) -> &[Word] {
        subject(&self.words)
    }
}

/// The words from the command that these are really about.
fn subject(words: &[Word]) -> &[Word] {
    let mut rest = words;
    while let Some((name, carried)) = rest.split_first()
        && let Some((_, with_word)) = CARRIERS.iter().find(|(carrier, _)| *carrier == name.plain)
    {
        let mut at = 0;
        // What `timeout` is given first is how long.
        let mut own = usize::from(name.plain == "timeout");
        while let Some(word) = carried.get(at) {
            let word = &word.plain;
            if with_word.contains(&word.as_str()) {
                at += 2;
            } else if word.starts_with('-') || is_assignment(word) {
                at += 1;
            } else if own > 0 {
                own -= 1;
                at += 1;
            } else {
                break;
            }
        }
        match carried.get(at..) {
            Some(next) if next.first().is_some_and(|word| !word.plain.is_empty()) => {
                rest = next;
            }
            _ => break,
        }
    }
    rest
}

/// `NAME=…`, which isn't a command yet.
fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        let name = name.strip_suffix('+').unwrap_or(name);
        let name = name.split_once('[').map_or(name, |(name, _)| name);
        !name.is_empty()
            && name.chars().all(is_name)
            && !name.starts_with(|c: char| c.is_ascii_digit())
    })
}

fn is_name(character: char) -> bool {
    character.is_ascii_alphanumeric() || character == '_'
}

/// What opened a level, and so what ends it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Level {
    /// The whole text.
    Text,
    /// `(`, or the list after `name=(`.
    Round,
    /// `$(` or `<(`, inside a word.
    Substitution,
    Backtick,
}

/// The commands at one level, as far as they have been read.
struct Commands {
    level: Level,
    words: Vec<Word>,
    word: Option<Open>,
    /// Inside `"`.
    double: bool,
    /// The next word is a file, or ends a here-document.
    after: After,
    /// A list after `name=(` has values, not commands.
    is_list: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum After {
    Nothing,
    Redirection,
    HereDocument,
}

/// A word that is being read.
struct Open {
    start: usize,
    plain: String,
    quoted: bool,
    breaks: Vec<usize>,
    /// Where the piece starts, in the text and in `plain`, and where the last
    /// name in its path does.
    piece: (usize, usize),
    name: (usize, usize),
    quote_at: usize,
    unknown_at: Option<usize>,
}

impl Commands {
    fn new(level: Level) -> Self {
        Self {
            level,
            words: Vec::new(),
            word: None,
            double: false,
            after: After::Nothing,
            is_list: false,
        }
    }
}

struct Reader<'a> {
    /// The text up to the cursor.
    text: &'a str,
    at: usize,
    levels: Vec<Commands>,
    /// The commands that have ended, but for those inside a word.
    ended: Vec<Vec<Word>>,
    /// Lines to skip when this one ends, up to each of these.
    documents: Vec<String>,
}

/// Something that ends the reading early.
enum Stop {
    /// The cursor is in something that is no command: a comment, a sum, the text
    /// of a here-document.
    Nowhere,
    /// It is at the end of a variable's name, which starts there.
    Variable { start: usize, braces: bool },
    /// It is inside `'`.
    Single,
}

/// What the cursor is on, `cursor` bytes into the text. None where there is no
/// command to help with.
pub fn here(text: &str, cursor: usize) -> Option<Here> {
    let mut reader = Reader {
        text: text.get(..cursor)?,
        at: 0,
        levels: vec![Commands::new(Level::Text)],
        documents: Vec::new(),
        ended: Vec::new(),
    };
    let stop = loop {
        match reader.step() {
            Ok(true) => {}
            Ok(false) => break None,
            Err(stop) => break Some(stop),
        }
    };
    reader.finish(stop)
}

/// These take no time of their own, or only begin something longer.
const NOT_IT: &[&str] = &[
    ".", ":", "[", "[[", "alias", "case", "cd", "clear", "declare", "echo", "eval", "exit",
    "export", "false", "for", "function", "local", "popd", "printf", "pushd", "read", "select",
    "set", "shopt", "source", "test", "trap", "true", "type", "ulimit", "umask", "unalias",
    "unset", "wait",
];

/// The words of the command that a text is about, for a person: `cargo build` in
/// `cd src && time cargo build | tee log`. Empty if there is none.
pub fn main_command(text: &str) -> Vec<String> {
    let mut reader = Reader {
        text,
        at: 0,
        levels: vec![Commands::new(Level::Text)],
        documents: Vec::new(),
        ended: Vec::new(),
    };
    while let Ok(true) = reader.step() {}
    reader.end_command();
    let all = reader.ended.iter().map(|words| subject(words));
    let found = all.into_iter().find(|words| {
        let name = words.first().map(|word| word.plain.as_str());
        name.is_some_and(|name| !name.is_empty() && !NOT_IT.contains(&name))
    });
    let words = found.unwrap_or_default().iter();
    words.map(|word| word.plain.clone()).collect()
}

/// Where the command ends that the cursor is in, for putting another in its
/// place. Its start is that of the first word [`here`] gives.
pub fn end_of_command(text: &str, cursor: usize) -> usize {
    /// Nobody writes a longer one by hand, and this looks at every letter.
    const FAR: usize = 2000;
    let start = |at: usize| here(text, at).map(|here| here.words[0].start);
    let Some(first) = start(cursor) else {
        return cursor;
    };
    // Further on it can be in a command inside this one, and then in this one again.
    let after = text[cursor..].char_indices().take(FAR);
    let end = after
        .map(|(at, character)| cursor + at + character.len_utf8())
        .filter(|next| start(*next) == Some(first))
        .last()
        .unwrap_or(cursor);
    cursor.max(text[..end].trim_end().len())
}

impl Reader<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.at..].chars().next()
    }

    fn next(&mut self) -> Option<char> {
        let next = self.peek()?;
        self.at += next.len_utf8();
        Some(next)
    }

    fn eat(&mut self, expected: char) -> bool {
        let is_there = self.peek() == Some(expected);
        if is_there {
            self.at += expected.len_utf8();
        }
        is_there
    }

    fn level(&mut self) -> &mut Commands {
        self.levels.last_mut().expect("the text itself")
    }

    /// The word being read, which starts here if there is none.
    fn word(&mut self, start: usize) -> &mut Open {
        self.level().word.get_or_insert_with(|| Open {
            start,
            plain: String::new(),
            quoted: false,
            breaks: Vec::new(),
            piece: (start, 0),
            name: (start, 0),
            quote_at: start,
            unknown_at: None,
        })
    }

    /// A character of a word, which starts at `start` if there is none yet.
    fn add(&mut self, start: usize, character: char) {
        let end = self.at;
        let word = self.word(start);
        word.plain.push(character);
        if character == '/' {
            word.name = (end, word.plain.len());
        }
    }

    /// Something in a word that isn't there to be read.
    fn add_unknown(&mut self, start: usize) {
        self.word(start).unknown_at = Some(start);
    }

    /// Read one thing. False at the end.
    fn step(&mut self) -> Result<bool, Stop> {
        let start = self.at;
        let Some(character) = self.next() else {
            return Ok(false);
        };
        if self.level().double {
            match character {
                '"' => self.level().double = false,
                '\\' => match self.next() {
                    Some('\n') | None => {}
                    Some(next) => {
                        if !"$`\"\\".contains(next) {
                            self.add(start, '\\');
                        }
                        self.add(start, next);
                    }
                },
                '$' => self.dollar(start)?,
                '`' => self.backtick(start),
                character => self.add(start, character),
            }
            return Ok(true);
        }
        match character {
            ' ' | '\t' => self.end_word(),
            '\n' => {
                self.end_command();
                self.skip_documents()?;
            }
            ';' | '|' => self.end_command(),
            '&' if self.eat('>') => {
                self.eat('>');
                self.end_word();
                self.level().after = After::Redirection;
            }
            '&' => self.end_command(),
            '<' | '>' => self.redirection(start, character),
            '(' => self.round(start)?,
            ')' => self.close_round(),
            '#' if self.level().word.is_none() => loop {
                match self.peek() {
                    None => return Err(Stop::Nowhere),
                    Some('\n') => break,
                    Some(_) => self.next(),
                };
            },
            '\'' => {
                self.open_quote(start);
                loop {
                    match self.next() {
                        None => return Err(Stop::Single),
                        Some('\'') => break,
                        Some(inside) => self.add(start, inside),
                    }
                }
            }
            '"' => {
                self.open_quote(start);
                self.level().double = true;
            }
            '\\' => match self.next() {
                Some('\n') => {}
                Some(next) => {
                    self.word(start).quoted = true;
                    self.add(start, next);
                }
                None => {
                    self.word(start);
                }
            },
            '$' => self.dollar(start)?,
            '`' => self.backtick(start),
            character => {
                let end = self.at;
                self.add(start, character);
                if matches!(character, '=' | ':') {
                    let word = self.word(start);
                    word.breaks.push(start - word.start);
                    word.piece = (end, word.plain.len());
                    word.name = word.piece;
                }
            }
        }
        Ok(true)
    }

    fn open_quote(&mut self, start: usize) {
        let word = self.word(start);
        word.quoted = true;
        word.quote_at = start;
    }

    /// After a `$`.
    fn dollar(&mut self, start: usize) -> Result<(), Stop> {
        match self.peek() {
            Some('(') => {
                self.next();
                self.add_unknown(start);
                if self.eat('(') {
                    return self.sum();
                }
                self.levels.push(Commands::new(Level::Substitution));
            }
            Some('{') => {
                self.next();
                let from = self.at;
                while self.peek().is_some_and(is_name) {
                    self.next();
                }
                self.word(start);
                if self.peek().is_none() {
                    return Err(Stop::Variable {
                        start: from,
                        braces: true,
                    });
                }
                loop {
                    match self.next() {
                        None => return Err(Stop::Nowhere),
                        Some('}') => break,
                        Some(_) => {}
                    }
                }
                self.add_variable(start);
            }
            Some('\'') if !self.level().double => {
                self.next();
                self.open_quote(start);
                loop {
                    match self.next() {
                        None => return Err(Stop::Nowhere),
                        Some('\'') => break,
                        Some('\\') => {
                            self.next();
                            self.add_unknown(start);
                        }
                        Some(inside) => self.add(start, inside),
                    }
                }
            }
            Some(first) if is_name(first) => {
                let from = self.at;
                while self.peek().is_some_and(is_name) {
                    self.next();
                }
                self.word(start);
                if self.peek().is_none() {
                    return Err(Stop::Variable {
                        start: from,
                        braces: false,
                    });
                }
                self.add_variable(start);
            }
            None => {
                self.word(start);
                return Err(Stop::Variable {
                    start: self.at,
                    braces: false,
                });
            }
            Some(_) => self.add(start, '$'),
        }
        Ok(())
    }

    /// A variable stays in the word as it was written, from there to here.
    fn add_variable(&mut self, start: usize) {
        let written = &self.text[start..self.at];
        let word = self.word(start);
        word.plain.push_str(written);
        word.unknown_at = Some(start);
    }

    /// Skip `((…))` or `$((…))`.
    fn sum(&mut self) -> Result<(), Stop> {
        let mut open = 2;
        while open > 0 {
            match self.next() {
                None => return Err(Stop::Nowhere),
                Some('(') => open += 1,
                Some(')') => open -= 1,
                Some(_) => {}
            }
        }
        Ok(())
    }

    fn backtick(&mut self, start: usize) {
        if let Some(open) = self
            .levels
            .iter()
            .rposition(|commands| commands.level == Level::Backtick)
        {
            self.levels.truncate(open);
        } else {
            self.add_unknown(start);
            self.levels.push(Commands::new(Level::Backtick));
        }
    }

    fn redirection(&mut self, start: usize, character: char) {
        // `2>`: the number is no word.
        let is_number = self.level().word.as_ref().is_some_and(|word| {
            !word.quoted && !word.plain.is_empty() && word.plain.bytes().all(|b| b.is_ascii_digit())
        });
        if is_number {
            self.level().word = None;
        }
        self.end_word();
        if self.eat('(') {
            self.add_unknown(start);
            self.levels.push(Commands::new(Level::Substitution));
            return;
        }
        let after = if character == '<' && self.eat('<') {
            if self.eat('<') {
                After::Nothing
            } else {
                self.eat('-');
                After::HereDocument
            }
        } else {
            let _ = self.eat('>') || self.eat('|') || self.eat('&');
            After::Redirection
        };
        self.level().after = after;
    }

    fn round(&mut self, start: usize) -> Result<(), Stop> {
        let (last, is_value) = match &self.level().word {
            Some(word) => (word.plain.chars().last(), is_assignment(&word.plain)),
            None => (None, false),
        };
        match last {
            // `name=(`
            Some('=') if is_value => {
                let mut list = Commands::new(Level::Round);
                list.is_list = true;
                self.levels.push(list);
            }
            // A pattern such as `!(a|b)`
            Some('!' | '@' | '+' | '*' | '?') => {
                self.add(start, '(');
                let mut open = 1;
                while open > 0 {
                    let Some(next) = self.next() else {
                        return Err(Stop::Nowhere);
                    };
                    open += i32::from(next == '(') - i32::from(next == ')');
                    self.add(start, next);
                }
            }
            // `name()`
            Some(_) => {
                self.eat(')');
                self.end_command();
            }
            None if self.level().words.is_empty() && self.eat('(') => self.sum()?,
            None => self.levels.push(Commands::new(Level::Round)),
        }
        Ok(())
    }

    fn close_round(&mut self) {
        match self.level().level {
            Level::Round => {
                let is_list = self.level().is_list;
                self.end_command();
                self.levels.pop();
                if !is_list {
                    self.end_command();
                }
            }
            // The word it is in goes on.
            Level::Substitution => {
                self.levels.pop();
            }
            // `a)` in `case`
            Level::Text | Level::Backtick => self.end_command(),
        }
    }

    fn end_word(&mut self) {
        let end = self.at;
        let level = self.level();
        let Some(word) = level.word.take() else {
            return;
        };
        match std::mem::replace(&mut level.after, After::Nothing) {
            After::Redirection => return,
            After::HereDocument => {
                self.documents.push(word.plain);
                return;
            }
            After::Nothing => {}
        }
        let is_first = level.words.is_empty() && !level.is_list;
        if is_first && !word.quoted && BEFORE.contains(&word.plain.as_str()) {
            return;
        }
        if is_first && is_assignment(&word.plain) {
            return;
        }
        // The space, or whatever ended it, has been read.
        let end = end - 1;
        level.words.push(word.closed(end));
    }

    fn end_command(&mut self) {
        self.end_word();
        let level = self.level();
        let words = std::mem::take(&mut level.words);
        level.after = After::Nothing;
        let in_a_word = [Level::Substitution, Level::Backtick];
        let is_inside = self
            .levels
            .iter()
            .any(|commands| in_a_word.contains(&commands.level) || commands.is_list);
        if !words.is_empty() && !is_inside {
            self.ended.push(words);
        }
    }

    /// The lines of here-documents, which begin on the next line.
    fn skip_documents(&mut self) -> Result<(), Stop> {
        for end in std::mem::take(&mut self.documents) {
            loop {
                let rest = &self.text[self.at..];
                let Some((line, _)) = rest.split_once('\n') else {
                    return Err(Stop::Nowhere);
                };
                self.at += line.len() + 1;
                if line.trim_start_matches('\t') == end {
                    break;
                }
            }
        }
        Ok(())
    }

    fn finish(mut self, stop: Option<Stop>) -> Option<Here> {
        let cursor = self.text.len();
        let mut quote = if self.level().double {
            Quote::Double
        } else {
            Quote::None
        };
        let mut variable = None;
        match stop {
            Some(Stop::Nowhere) => return None,
            Some(Stop::Single) => quote = Quote::Single,
            Some(Stop::Variable { start, braces }) => variable = Some((start, braces)),
            None => {}
        }
        self.word(cursor);
        let level = self.levels.pop()?;
        let word = level.word?;
        if level.after == After::HereDocument {
            return None;
        }
        let is_first = level.words.is_empty() && !level.is_list;
        let is_value = is_first && is_assignment(&word.plain);
        let place = match variable {
            Some((_, braces)) => Place::Variable { braces },
            None if level.after == After::Redirection || is_value || level.is_list => Place::File,
            None if is_first => Place::Command,
            None => Place::Argument,
        };
        let piece = match variable {
            Some((start, _)) => Piece {
                start,
                plain: self.text[start..].to_string(),
                quote,
                quote_at: word.quote_at,
                name: (start, 0),
                unknown_at: None,
            },
            None => Piece {
                start: word.piece.0,
                plain: word.plain[word.piece.1..].to_string(),
                quote,
                quote_at: word.quote_at,
                name: (word.name.0, word.name.1 - word.piece.1),
                unknown_at: word.unknown_at,
            },
        };
        let mut words = level.words;
        words.push(word.closed(cursor));
        Some(Here {
            words,
            place,
            piece,
        })
    }
}

impl Piece {
    /// Where bash has the word start that it completes: after a quote that is
    /// still open.
    pub fn for_bash(&self) -> usize {
        if self.quote != Quote::None && self.quote_at >= self.start {
            self.quote_at + 1
        } else {
            self.start
        }
    }

    /// The name of the file that is being written, after its folder.
    pub fn name(&self) -> &str {
        &self.plain[self.name.1..]
    }

    /// Complete that name: what to write, from where on. What comes before it
    /// stays as it is, also a `~` or a variable. `done` closes the quote. None if
    /// the name has something in it that only the shell knows.
    pub fn with_name(&self, name: &str, done: bool) -> Option<(usize, String)> {
        let start = self.name.0;
        if self.unknown_at.is_some_and(|at| at >= start) {
            return None;
        }
        let mark = match self.quote {
            Quote::None => "",
            Quote::Single => "'",
            Quote::Double => "\"",
        };
        let mut written = String::new();
        if self.quote != Quote::None && self.quote_at >= start {
            written.push_str(mark);
        }
        written.push_str(&quoted(name, self.quote, start == self.start));
        if done {
            written.push_str(mark);
        }
        Some((start, written))
    }
}

impl Open {
    fn closed(self, end: usize) -> Word {
        Word {
            start: self.start,
            end,
            plain: self.plain,
            breaks: self.breaks,
        }
    }
}

/// Write `text` so that the shell takes it as it is. `quote` is the one that is
/// open in front of it, and stays open. `is_start`: it starts the word.
pub fn quoted(text: &str, quote: Quote, is_start: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for (at, character) in text.char_indices() {
        match quote {
            Quote::Single if character == '\'' => out.push_str("'\\''"),
            Quote::Double if "\"$`\\".contains(character) => out.extend(['\\', character]),
            Quote::None if needs_quoting(character, at == 0 && is_start) => {
                out.extend(['\\', character]);
            }
            _ => out.push(character),
        }
    }
    out
}

fn needs_quoting(character: char, is_first: bool) -> bool {
    match character {
        '~' | '#' => is_first,
        character => " \t\"'\\`$&;|<>()*?[]{}!".contains(character),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words, with `|` in the text for the cursor.
    fn at(text: &str) -> Option<(Vec<String>, Place, String)> {
        let cursor = text.find('|').expect("a cursor");
        let text = text.replacen('|', "", 1);
        let here = here(&text, cursor)?;
        for word in &here.words {
            assert!(text.is_char_boundary(word.start) && word.end <= cursor);
        }
        let words = here.words.iter().map(|word| word.plain.clone()).collect();
        Some((words, here.place, here.piece.plain))
    }

    #[track_caller]
    fn assert_at(text: &str, words: &[&str], place: Place, piece: &str) {
        let words: Vec<String> = words.iter().map(|word| word.to_string()).collect();
        assert_eq!(at(text), Some((words, place, piece.to_string())), "{text}");
    }

    use Place::{Argument, Command, File};

    #[test]
    fn the_word_at_the_cursor_is_a_name_or_something_it_is_given() {
        assert_at("|", &[""], Command, "");
        assert_at("gi|t", &["gi"], Command, "gi");
        assert_at("git |", &["git", ""], Argument, "");
        assert_at("git  commit -m|", &["git", "commit", "-m"], Argument, "-m");
        assert_at("  ls  a| b", &["ls", "a"], Argument, "a");
    }

    #[test]
    fn a_new_command_starts_after_each_of_these() {
        for before in [
            "ls; ",
            "ls;",
            "ls\n",
            "ls && ",
            "ls || ",
            "ls ¦ ",
            "ls & ",
            "( ",
            "(ls; ",
            "echo $(",
            "echo \"a $(",
            "echo `",
            "cat <(",
            "if ",
            "if x; then ",
            "for i in 1 2; do ",
            "while ",
            "! ",
            "{ ",
            "time ",
            "f() { ",
            "f() {\n",
            "case x in\n  a) ",
            "case x in a) ls;; b) ",
            "x=$(",
            "FOO=1 ",
            "A=1 B='2 3' ",
            "2>&1 ls; ",
            "ls 2>&1 ¦ ",
            "ls &>log; ",
            "a=(1 2); ",
            "((1 + 2)); ",
            "# note\n",
            "echo a#b; ",
            "cat <<EOF\nif x; (\nEOF\n",
            "echo $((1+2)); ",
            "ls !(a¦b); ",
            "echo 'it''s; ('; ",
            "echo \"a; b\"; ",
            "echo a\\; ; ",
            "x[1]=3 ",
            "} ",
        ] {
            // The cursor is `|`, so a pipe is `¦` here.
            let text = format!("{before}gi").replace('¦', "|");
            let found = here(&text, text.len()).unwrap_or_else(|| panic!("{text:?}"));
            let words: Vec<&str> = found.words.iter().map(|word| word.plain.as_str()).collect();
            assert_eq!((words, found.place), (vec!["gi"], Command), "{text:?}");
        }
    }

    #[test]
    fn quotes_and_backslashes_belong_to_the_word() {
        assert_at("cat 'my file|", &["cat", "my file"], Argument, "my file");
        assert_at("cat \"my file|", &["cat", "my file"], Argument, "my file");
        assert_at("cat my\\ fi|", &["cat", "my fi"], Argument, "my fi");
        assert_at("cat 'a b' c|", &["cat", "a b", "c"], Argument, "c");
        assert_at("echo \"a \\\" b|", &["echo", "a \" b"], Argument, "a \" b");
        assert_at("make \\\n  tes|", &["make", "tes"], Argument, "tes");
        assert_at("echo é ü|", &["echo", "é", "ü"], Argument, "ü");
        let quote = |text: &str| here(text, text.len()).map(|here| here.piece.quote);
        assert_eq!(quote("cat 'a"), Some(Quote::Single));
        assert_eq!(quote("cat \"a $(ls) b"), Some(Quote::Double));
        assert_eq!(quote("cat 'a'b"), Some(Quote::None));
        assert_eq!(quote("cat \"$(cat 'x"), Some(Quote::Single));
    }

    #[test]
    fn what_goes_to_a_file_is_no_word_of_the_command() {
        assert_at("ls > ou|", &["ls", "ou"], File, "ou");
        assert_at("ls >ou|", &["ls", "ou"], File, "ou");
        assert_at("sort < in|", &["sort", "in"], File, "in");
        assert_at("ls >out 2>/dev/null -|", &["ls", "-"], Argument, "-");
        assert_at("ls 2>> lo|", &["ls", "lo"], File, "lo");
        assert_at("ls &> lo|", &["ls", "lo"], File, "lo");
        assert_at("cat <<< te|", &["cat", "te"], Argument, "te");
        assert_at("FOO=./b|", &["FOO=./b"], File, "./b");
        assert_at("a=(on tw|", &["on", "tw"], File, "tw");
        assert_at("echo 2 >x 3|", &["echo", "2", "3"], Argument, "3");
    }

    #[test]
    fn variables_are_known_by_their_dollar() {
        let variable = |braces| Place::Variable { braces };
        assert_at("echo $HO|", &["echo", ""], variable(false), "HO");
        assert_at("echo ${HO|", &["echo", ""], variable(true), "HO");
        assert_at("echo \"at $HO|", &["echo", "at "], variable(false), "HO");
        assert_at("cd $|", &["cd", ""], variable(false), "");
        // After its end the word goes on.
        assert_at("ls $HOME/sr|", &["ls", "$HOME/sr"], Argument, "$HOME/sr");
        let braces = "${HOME%/}/sr";
        assert_at(&format!("ls {braces}|"), &["ls", braces], Argument, braces);
    }

    #[test]
    fn some_places_are_no_command() {
        for text in [
            "ls # list i|",
            "echo $((1 + |",
            "((x|",
            "cat <<EOF\nsome te|",
            "cat <<EO|",
            "echo ${x:-|",
            "echo $'a|",
        ] {
            assert_eq!(at(text), None, "{text}");
        }
        assert_eq!(here("é", 1), None, "in the middle of a letter");
    }

    #[test]
    fn a_value_after_an_equals_sign_is_a_piece_of_its_own() {
        assert_at("ls --color=au|", &["ls", "--color=au"], Argument, "au");
        assert_at("scp host:sr|", &["scp", "host:sr"], Argument, "sr");
        assert_at("ls --color=|", &["ls", "--color="], Argument, "");
        assert_at("ls 'a=b|", &["ls", "a=b"], Argument, "a=b");
        let bash = |text: &str| {
            let here = here(text, text.len()).expect("a command");
            here.for_bash(text)
        };
        assert_eq!(bash("ls --color=au"), ["ls", "--color", "=", "au"]);
        assert_eq!(bash("ls --color="), ["ls", "--color", "="]);
        assert_eq!(
            bash("scp me@host:a::b "),
            ["scp", "me@host", ":", "a", "::", "b", ""]
        );
        assert_eq!(bash("cat 'a=b' >x c\\ d"), ["cat", "'a=b'", "c\\ d"]);
        assert_eq!(bash("git "), ["git", ""]);
    }

    #[test]
    fn the_command_that_is_meant_can_come_after_another() {
        let meant = |text: &str| {
            let here = here(text, text.len()).expect("a command");
            let words = here.subject().iter().map(|word| word.plain.clone());
            words.collect::<Vec<_>>().join(" ")
        };
        assert_eq!(meant("sudo apt install x"), "apt install x");
        assert_eq!(meant("sudo -u me -E apt"), "apt");
        assert_eq!(meant("sudo -"), "sudo -");
        assert_eq!(meant("sudo "), "sudo ");
        assert_eq!(meant("sudo -u "), "sudo -u ");
        assert_eq!(meant("env A=1 make -j"), "make -j");
        assert_eq!(meant("timeout -k 5 10 tar x"), "tar x");
        assert_eq!(meant("sudo nice -n 5 tar x"), "tar x");
        assert_eq!(meant("ls sudo tar"), "ls sudo tar");
    }

    #[test]
    fn a_longer_text_is_about_the_command_that_takes_its_time() {
        for (text, expected) in [
            ("cargo build --release", "cargo build --release"),
            ("cd src && time cargo build | tee log", "cargo build"),
            ("sudo -u me apt install x", "apt install x"),
            ("FOO=1 make -j8 >log 2>&1", "make -j8"),
            ("for i in 1 2; do\n  sleep $i\ndone", "sleep $i"),
            ("if [ -f x ]; then ./build.sh; fi", "./build.sh"),
            ("(cd x; npm run dev)", "npm run dev"),
            ("x=$(curl -s a) && wget b", "wget b"),
            ("a=(one two); ls", "ls"),
            ("cat <<EOF\nrm -r x\nEOF\nmake", "cat"),
            ("echo a; echo b", ""),
            ("# nothing", ""),
            ("", ""),
            ("sleep 5 # a while", "sleep 5"),
            ("while read x; do curl $x; done <list", "curl $x"),
        ] {
            assert_eq!(main_command(text).join(" "), expected, "{text:?}");
        }
    }

    #[test]
    fn a_file_is_completed_after_its_last_slash() {
        let with = |text: &str, name: &str, done: bool| {
            let piece = here(text, text.len()).expect("a command").piece;
            let (start, written) = piece.with_name(name, done)?;
            Some(format!("{}{written}", &text[..start]))
        };
        let file = "my file";
        for (text, expected) in [
            ("cat ", r"cat my\ file"),
            ("cat m", r"cat my\ file"),
            ("cat my\\ f", r"cat my\ file"),
            ("cat 'my f", "cat 'my file'"),
            ("cat \"my f", "cat \"my file\""),
            ("cat ~/m", r"cat ~/my\ file"),
            ("cat $HOME/m", r"cat $HOME/my\ file"),
            ("cat \"$HOME/m", "cat \"$HOME/my file\""),
            ("cat 'a b'/m", r"cat 'a b'/my\ file"),
            ("cat 'my 'f", r"cat my\ file"),
            ("cat 'a b/m", "cat 'a b/my file'"),
            ("tar --file=m", r"tar --file=my\ file"),
            ("tar --file=\"m", "tar --file=\"my file\""),
            ("ls >m", r"ls >my\ file"),
            ("A=m", r"A=my\ file"),
        ] {
            assert_eq!(with(text, file, true).as_deref(), Some(expected), "{text}");
        }
        assert_eq!(with("cat 'm", file, false).as_deref(), Some("cat 'my file"));
        assert_eq!(
            with("cat 'it'\\''", "it's", true).as_deref(),
            Some("cat 'it'\\''s'")
        );
        // A name that starts so means something else, but not after a slash.
        assert_eq!(with("cat ", "~x", true).as_deref(), Some(r"cat \~x"));
        assert_eq!(with("cat ./", "~x", true).as_deref(), Some("cat ./~x"));
        for unknown in ["cat $A", "cat a$(ls)b", "cat `ls`x"] {
            let is_known = here(unknown, unknown.len()).is_some_and(|here| {
                here.place == Argument && here.piece.with_name("x", true).is_some()
            });
            assert!(!is_known, "{unknown}");
        }
        assert_eq!(
            with("cat $(ls)/m", file, true).as_deref(),
            Some(r"cat $(ls)/my\ file")
        );
        let bash = |text: &str| here(text, text.len()).map(|here| here.piece.for_bash());
        assert_eq!(bash("cat 'my f"), Some(5));
        assert_eq!(bash("cat 'a' my"), Some(8));
        assert_eq!(bash("cat --x=\"my"), Some(9));
    }

    #[test]
    fn a_command_ends_where_the_next_one_starts() {
        let rest = |text: &str| {
            // The cursor is `|`, so a pipe is `¦` here.
            let (before, after) = text.split_once('|').expect("a cursor");
            let [before, after] = [before, after].map(|text| text.replace('¦', "|"));
            let text = format!("{before}{after}");
            text[before.len()..end_of_command(&text, before.len())].to_string()
        };
        assert_eq!(rest("ta|r xf a.tar  ¦ less"), "r xf a.tar");
        assert_eq!(
            rest("tar| 'a ¦ b' $(ls; ls) c; ls"),
            " 'a ¦ b' $(ls; ls) c".replace('¦', "|")
        );
        assert_eq!(rest("tar|\nls"), "");
        assert_eq!(rest("ls ¦ ta|r x"), "r x");
        assert_eq!(rest("tar x|"), "");
        assert_eq!(rest("tar | x"), " x");
        assert_eq!(rest("echo| $((1+2)) x"), " $((1+2)) x");
    }

    #[test]
    fn a_quoted_text_reads_back_as_it_was() {
        for text in [
            "plain",
            "my file.txt",
            "it's",
            "a\"b",
            "$HOME",
            "a\\b",
            "~x",
            "#x",
            "a~b#c",
            "(1) [2] {3}",
            "a&b;c|d<e>f*g?h!i`j`",
            "ünï cödé",
        ] {
            for (quote, open) in [
                (Quote::None, ""),
                (Quote::Single, "'"),
                (Quote::Double, "\""),
            ] {
                let written = format!("cat {open}{}", quoted(text, quote, true));
                let here = here(&written, written.len()).expect("a command");
                assert_eq!(here.piece.plain, text, "{written}");
                assert_eq!(here.piece.quote, quote, "{written}");
                assert_eq!(here.words.len(), 2, "{written}");
            }
        }
        assert_eq!(quoted("a~b", Quote::None, true), "a~b");
        assert_eq!(quoted("~b", Quote::None, false), "~b");
    }
}
