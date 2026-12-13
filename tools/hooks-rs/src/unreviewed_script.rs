//! The first script a worker's Bash call runs that no reviewer saw. Reviewed means byte for byte
//! the file at the same path in the main checkout (the file, not a ref: the worker can move a
//! ref), in a call whose other commands change nothing. A call this module cannot read asks.

use crate::common::project_dir;
use crate::worker_permission::{command_word, inline_code};
use crate::worker_reads::read_only;
use std::collections::VecDeque;
use std::io::Read;
use std::iter::Peekable;
use std::path::{Component, Path, PathBuf};
use std::str::Chars;

/// Variables through which a name can come to run another file.
const RESOLVERS: [&str; 7] = [
    "PATH", "path", "FPATH", "fpath", "BASH_ENV", "ENV", "ZDOTDIR",
];

/// Words that open or close a compound command and run nothing themselves.
const KEYWORDS: [&str; 12] = [
    "{", "}", "!", "if", "then", "elif", "else", "fi", "do", "done", "while", "until",
];

/// Directories the worker's sandbox cannot write.
const SYSTEM: [&str; 4] = ["/bin", "/sbin", "/usr", "/opt"];

/// The first four bytes of an ELF or a Mach-O executable, in either byte order.
const EXECUTABLES: [[u8; 4]; 7] = [
    *b"\x7fELF",
    [0xfe, 0xed, 0xfa, 0xce],
    [0xfe, 0xed, 0xfa, 0xcf],
    [0xce, 0xfa, 0xed, 0xfe],
    [0xcf, 0xfa, 0xed, 0xfe],
    [0xca, 0xfe, 0xba, 0xbe],
    [0xbe, 0xba, 0xfe, 0xca],
];

#[derive(Clone, Default)]
struct Word {
    text: String,
    /// The shell changes it before use: an expansion or a glob.
    expands: bool,
    quoted: bool,
}

#[derive(Clone, Default)]
struct Simple {
    words: Vec<Word>,
    /// Whether a redirect writes a file.
    writes: bool,
    input: Option<Word>,
    /// The text of a heredoc or here-string.
    text: Option<String>,
}

#[derive(Default)]
struct Parser {
    found: Vec<Simple>,
    /// Whether the text holds a form that makes the whole call ask: a function, a brace or a
    /// glob qualifier that can hide a command, or a heredoc that never ends.
    asks: bool,
}

/// A heredoc whose body starts at the next newline.
struct Heredoc {
    command: Option<usize>,
    end: Word,
}

impl Parser {
    /// Read commands up to the `)` that closes this level, or to the end.
    fn commands(&mut self, chars: &mut Peekable<Chars>) {
        let mut command = Simple::default();
        let mut word: Option<Word> = None;
        let mut redirect: Option<String> = None;
        let mut heredocs: Vec<Heredoc> = Vec::new();
        let mut depth = 0;
        loop {
            let next = chars.next();
            let ends = matches!(
                next,
                None | Some(' ' | '\t' | '\r' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>')
            );
            // A number glued to a redirect is its descriptor, no argument.
            if matches!(next, Some('<' | '>'))
                && word
                    .as_ref()
                    .is_some_and(|w| !w.quoted && w.text.bytes().all(|c| c.is_ascii_digit()))
            {
                word = None;
            }
            // A `(` glued to a glob holds a zsh qualifier, which can run code.
            self.asks |= next == Some('(')
                && word
                    .as_ref()
                    .is_some_and(|w| w.expands && !w.text.ends_with('='));
            if ends {
                if let Some(done) = word.take() {
                    match redirect.take().as_deref() {
                        None => {
                            // zsh opens a block after `if x`, where bash sees an argument.
                            self.asks |= !done.quoted
                                && matches!(done.text.as_str(), "{" | "}")
                                && !command
                                    .words
                                    .iter()
                                    .all(|w| KEYWORDS.contains(&w.text.as_str()));
                            command.words.push(done);
                        }
                        Some("<<<") => command.text = Some(done.text),
                        Some("<<" | "<<-") => heredocs.push(Heredoc {
                            command: None,
                            end: done,
                        }),
                        Some("<") => command.input = Some(done),
                        Some(op) => {
                            let descriptor = op.ends_with('&')
                                && done.text.bytes().all(|c| c.is_ascii_digit() || c == b'-');
                            command.writes |=
                                op.contains('>') && !descriptor && done.text != "/dev/null";
                        }
                    }
                }
            }
            let Some(c) = next else { break };
            match c {
                ' ' | '\t' | '\r' => {}
                '\n' | ';' | '|' | '(' | ')' | '&' if !(c == '&' && chars.peek() == Some(&'>')) => {
                    if c == ')' && depth == 0 {
                        break;
                    }
                    if c == '(' && chars.peek() == Some(&')') && !command.words.is_empty() {
                        self.asks |= !command.words.last().is_some_and(|w| w.text.ends_with('='));
                    }
                    depth += i32::from(c == '(') - i32::from(c == ')');
                    for heredoc in &mut heredocs {
                        heredoc.command.get_or_insert(self.found.len());
                    }
                    if !command.words.is_empty() || command.writes {
                        self.found.push(std::mem::take(&mut command));
                    }
                    if c == '\n' {
                        for heredoc in heredocs.drain(..) {
                            self.heredoc(chars, heredoc);
                        }
                    }
                }
                '<' | '>' | '&' => {
                    if chars.next_if_eq(&'(').is_some() {
                        self.commands(chars);
                        word = Some(Word {
                            expands: true,
                            ..Word::default()
                        });
                        continue;
                    }
                    let mut op = String::from(c);
                    while let Some(more) = chars.next_if(|c| "<>&|-".contains(*c)) {
                        op.push(more);
                    }
                    redirect = Some(op);
                }
                '\\' if chars.next_if_eq(&'\n').is_some() => {}
                '#' if word.is_none() => while chars.next_if(|c| *c != '\n').is_some() {},
                _ => {
                    let started = word.is_some();
                    let word = word.get_or_insert_default();
                    match c {
                        '\\' => {
                            word.quoted = true;
                            word.text.extend(chars.next());
                        }
                        '\'' => {
                            word.quoted = true;
                            word.text.extend(chars.by_ref().take_while(|c| *c != '\''));
                        }
                        '"' => {
                            word.quoted = true;
                            self.expanding(chars, Some('"'), word);
                        }
                        '`' => self.backticks(chars, word),
                        '$' if chars.next_if_eq(&'\'').is_some() => ansi_c(chars, word),
                        '$' => self.dollar(chars, word),
                        '~' if !started && chars.peek() == Some(&'/') => {
                            match std::env::var("HOME") {
                                Ok(home) => word.text.push_str(&home),
                                Err(_) => word.expands = true,
                            }
                        }
                        _ => {
                            word.expands |= "*?[{".contains(c) || c == '~' && !started;
                            word.text.push(c);
                        }
                    }
                }
            }
        }
        self.asks |= !heredocs.is_empty();
        if !command.words.is_empty() || command.writes {
            self.found.push(command);
        }
    }

    /// Text in which only expansions act: inside double quotes, or a heredoc body.
    fn expanding(&mut self, chars: &mut Peekable<Chars>, end: Option<char>, word: &mut Word) {
        while let Some(c) = chars.next() {
            match c {
                c if Some(c) == end => return,
                '\\' => match chars.next() {
                    Some('\n') | None => {}
                    Some(c) => word.text.push(c),
                },
                '`' => self.backticks(chars, word),
                '$' => self.dollar(chars, word),
                c => word.text.push(c),
            }
        }
    }

    fn dollar(&mut self, chars: &mut Peekable<Chars>, word: &mut Word) {
        word.expands = true;
        word.text.push('$');
        if chars.next_if_eq(&'(').is_some() {
            self.commands(chars);
        }
    }

    fn backticks(&mut self, chars: &mut Peekable<Chars>, word: &mut Word) {
        word.expands = true;
        let inner: String = chars.by_ref().take_while(|c| *c != '`').collect();
        self.commands(&mut inner.chars().peekable());
    }

    fn heredoc(&mut self, chars: &mut Peekable<Chars>, heredoc: Heredoc) {
        let mut body = String::new();
        let mut ended = false;
        while !ended && chars.peek().is_some() {
            let line: String = chars.by_ref().take_while(|c| *c != '\n').collect();
            ended = line.trim_start_matches('\t') == heredoc.end.text;
            if !ended {
                body.push_str(&line);
                body.push('\n');
            }
        }
        // What the shell reads as arithmetic, `1<<3`, looks like a heredoc with no end.
        self.asks |= !ended;
        if !heredoc.end.quoted {
            self.expanding(&mut body.chars().peekable(), None, &mut Word::default());
        }
        let command = heredoc.command.and_then(|at| self.found.get_mut(at));
        if let Some(command) = command {
            command.text = Some(body);
        }
    }
}

/// The rest of a `$'...'` string, where a backslash escapes the next character.
fn ansi_c(chars: &mut Peekable<Chars>, word: &mut Word) {
    word.quoted = true;
    while let Some(c) = chars.next() {
        match c {
            '\'' => return,
            // An escape can spell any character.
            '\\' => {
                word.expands = true;
                word.text.extend(chars.next());
            }
            c => word.text.push(c),
        }
    }
}

/// What one command of the call runs.
#[derive(Default)]
struct Runs {
    /// Script files.
    files: Vec<Word>,
    /// Shell text to judge in its turn.
    code: Option<String>,
    /// A script no word names.
    unnamed: bool,
}

/// What a shell called with `args` runs.
fn shell(args: &[Word], command: &Simple) -> Runs {
    let mut runs = Runs::default();
    let mut inline = false;
    let mut stdin = false;
    let mut operand = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let text = arg.text.as_str();
        if matches!(text, "--" | "-") {
            operand = args.next();
            break;
        }
        if matches!(text, "--version" | "--help") {
            return runs;
        }
        if matches!(text, "--rcfile" | "--init-file") {
            runs.files.extend(args.next().cloned());
        } else if text.starts_with("--") {
        } else if text.len() > 1 && text.starts_with(['-', '+']) {
            inline |= inline_code("sh", text);
            stdin |= text.starts_with('-') && text.contains('s');
            if text.ends_with(['o', 'O']) {
                args.next();
            }
        } else {
            operand = Some(arg);
            break;
        }
    }
    match operand {
        Some(code) if inline => runs.code = Some(code.text.clone()),
        Some(file) if !stdin => runs.files.push(file.clone()),
        _ => {
            // With no script operand it reads its input, which a group or an `exec` around it
            // can have set.
            runs.code = command.text.clone();
            runs.files.extend(command.input.clone());
            runs.unnamed = command.input.is_none() && command.text.is_none();
        }
    }
    runs
}

/// Whether the words make a name resolve to another file.
fn renames(words: &[Word], at: usize, name: &str) -> bool {
    let sets = |word: &Word| {
        word.text
            .split_once('=')
            .is_some_and(|(key, _)| RESOLVERS.contains(&key.strip_suffix('+').unwrap_or(key)))
    };
    let args = words.get(at + 1..).unwrap_or_default();
    words[..at].iter().any(sets)
        || match name {
            "export" | "typeset" | "declare" | "local" | "readonly" => args.iter().any(sets),
            "read" | "for" | "select" | "printf" | "getopts" => args
                .iter()
                .any(|arg| RESOLVERS.contains(&arg.text.as_str())),
            "alias" => args.iter().any(|arg| arg.text.contains('=')),
            "hash" => !args.is_empty(),
            "function" => true,
            _ => false,
        }
}

struct Checkout {
    worktree: PathBuf,
    /// The main checkout, when the launcher named it.
    main: Option<PathBuf>,
    /// The directories the call may run in.
    dirs: Vec<PathBuf>,
    /// Whether a `cd` leads where the words do not say.
    lost: bool,
}

impl Checkout {
    fn enter(&mut self, args: &[Word]) {
        if self.lost {
            return;
        }
        // A shell searches CDPATH for any other target.
        let target = match args {
            [word] if !word.expands => Some(Path::new(&word.text)).filter(|target| {
                target.is_absolute()
                    || matches!(
                        target.components().next(),
                        Some(Component::CurDir | Component::ParentDir)
                    )
            }),
            _ => None,
        };
        if let Some(target) = target {
            let entered: Vec<PathBuf> = self.dirs.iter().map(|dir| dir.join(target)).collect();
            for dir in entered {
                if !self.dirs.contains(&dir) {
                    self.dirs.push(dir);
                }
            }
        }
        // Each `cd` can double the list, in a hook that runs on every call.
        if target.is_none() || self.dirs.len() > 8 {
            self.dirs.truncate(1);
            self.lost = true;
        }
    }

    /// The files the word may name.
    fn named(&self, word: &Word) -> Vec<PathBuf> {
        if word.expands || self.lost && Path::new(&word.text).is_relative() {
            return Vec::new();
        }
        self.dirs
            .iter()
            .map(|dir| dir.join(&word.text))
            .filter(|path| path.exists())
            .collect()
    }

    /// Whether every file the word may name is the main checkout's own at that path.
    fn reviewed(&self, word: &Word) -> bool {
        let Some(main) = &self.main else {
            return false;
        };
        // The worktrees can stand inside the main checkout, where a path reaches them again.
        let siblings = self.worktree.parent().filter(|dir| !main.starts_with(dir));
        let files = self.named(word);
        !files.is_empty()
            && files.iter().all(|file| {
                let Ok(real) = file.canonicalize() else {
                    return false;
                };
                let Ok(path) = real.strip_prefix(&self.worktree) else {
                    return false;
                };
                let Ok(trunk) = main.join(path).canonicalize() else {
                    return false;
                };
                !trunk.starts_with(&self.worktree)
                    && !siblings.is_some_and(|dir| trunk.starts_with(dir))
                    && !trunk.starts_with(main.join(".git"))
                    && std::fs::read(&real)
                        .is_ok_and(|text| std::fs::read(trunk).is_ok_and(|t| t == text))
            })
    }

    /// Whether running the word by its path needs no review: an executable binary which no other
    /// command of the call can have rewritten (`quiet`, or a place the sandbox cannot write).
    fn binary(&self, word: &Word, quiet: bool) -> bool {
        let refused = self.worktree.join(".claude");
        let files = self.named(word);
        !files.is_empty()
            && files.iter().all(|file| {
                let fixed = file.canonicalize().is_ok_and(|real| {
                    real.starts_with(&refused) || SYSTEM.iter().any(|dir| real.starts_with(dir))
                });
                (quiet || fixed) && is_executable(file)
            })
    }
}

fn is_executable(path: &Path) -> bool {
    let mut head = [0; 4];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut head))
        .is_ok()
        && EXECUTABLES.contains(&head)
}

/// Whether the command leaves every file as it was.
fn changes_nothing(command: &Simple) -> bool {
    let words: Vec<&str> = command
        .words
        .iter()
        .map(|word| word.text.as_str())
        .skip_while(|word| KEYWORDS.contains(word))
        .collect();
    !command.writes && (matches!(words.first(), None | Some(&"cd" | &"[[")) || read_only(&words))
}

fn parse(text: &str) -> (Vec<Simple>, bool) {
    let mut parser = Parser::default();
    let mut chars = text.chars().peekable();
    // A `)` with no `(` before it, as a `case` pattern has, ends one level only.
    while chars.peek().is_some() {
        parser.commands(&mut chars);
    }
    (parser.found, parser.asks)
}

/// One command of the call, judged.
struct Judged {
    text: String,
    /// Whether it leaves every file as it was.
    quiet: bool,
    /// The files it runs as shell scripts.
    scripts: Vec<Word>,
    /// Its command word, when that is a path or an expansion.
    by_path: Option<Word>,
}

/// The part of the call that runs a script no reviewer saw, or that can make a name run one.
pub(crate) fn unreviewed_script(command: &str, cwd: &str) -> Option<String> {
    let (found, mut asks) = parse(command);
    let root = |dir: PathBuf| dir.canonicalize().unwrap_or(dir);
    let mut checkout = Checkout {
        worktree: root(project_dir().into()),
        // Set by the launcher, so no `.git` file the call can reach chooses the trunk's copy.
        main: std::env::var_os("AGENT_GIT_COMMON_DIR")
            .and_then(|common| Path::new(&common).parent().map(Path::to_owned))
            .filter(|main| main.is_absolute())
            .map(root),
        dirs: vec![cwd.into()],
        lost: false,
    };
    let mut queue: VecDeque<Simple> = found.into();
    let mut commands = Vec::new();
    while let Some(command) = queue.pop_front() {
        let words: Vec<&str> = command.words.iter().map(|w| w.text.as_str()).collect();
        let (at, _) = command_word(&words);
        let word = command.words.get(at);
        let name = word.map_or("", |word| {
            let name = word.text.trim_start_matches('=');
            name.rsplit('/').next().unwrap_or(name)
        });
        let name = name.to_ascii_lowercase();
        let args = command.words.get(at + 1..).unwrap_or_default();
        // An option that holds a command, as `env -S'...'` glues it.
        let split = words[..at]
            .iter()
            .any(|word| word.starts_with('-') && word.contains(char::is_whitespace));
        if split || renames(&command.words, at, &name) {
            return Some(words.join(" "));
        }
        let mut quiet = changes_nothing(&command);
        let mut runs = Runs::default();
        match name.as_str() {
            // A command word with a blank in it is a string another command splits.
            _ if name.contains(char::is_whitespace) => runs.code = Some(words[at..].join(" ")),
            "bash" | "sh" | "zsh" | "dash" | "ksh" => runs = shell(args, &command),
            "source" | "." => {
                let file = args.iter().find(|arg| arg.text != "--");
                runs.files.extend(file.cloned());
            }
            "eval" => runs.code = Some(words[at + 1..].join(" ")),
            "trap" => {
                let code = args.iter().find(|arg| !arg.text.starts_with('-'));
                runs.code = code.map(|arg| arg.text.clone());
            }
            "cd" => checkout.enter(args),
            "find" => {
                for (i, arg) in args.iter().enumerate() {
                    if matches!(arg.text.as_str(), "-exec" | "-execdir" | "-ok" | "-okdir") {
                        queue.push_back(Simple {
                            words: args[i + 1..].to_vec(),
                            ..Simple::default()
                        });
                    }
                }
            }
            _ => {}
        }
        let by_path = word
            .filter(|w| {
                (w.text.contains('/') || w.expands) && !matches!(w.text.as_str(), "[" | "[[")
            })
            .filter(|_| runs.code.is_none())
            .cloned();
        if runs.unnamed {
            return Some(words.join(" "));
        }
        if let Some(code) = runs.code {
            let (inner, more) = parse(&code);
            asks |= more;
            queue.extend(inner);
            // The text it runs is judged command by command.
            quiet = !command.writes;
        }
        commands.push(Judged {
            text: words.join(" "),
            quiet,
            scripts: runs.files,
            by_path,
        });
    }
    if asks {
        return Some(command.to_owned());
    }
    let writers = commands.iter().filter(|command| !command.quiet).count();
    commands
        .into_iter()
        .find(|command| {
            // Its own redirects do not count: the shell opens them before it reads the script.
            let others = writers - usize::from(!command.quiet);
            let unreviewed = |file: &Word| others > 0 || !checkout.reviewed(file);
            command.scripts.iter().any(unreviewed)
                || command
                    .by_path
                    .as_ref()
                    .is_some_and(|path| !checkout.binary(path, others == 0) && unreviewed(path))
        })
        .map(|command| command.text)
}
