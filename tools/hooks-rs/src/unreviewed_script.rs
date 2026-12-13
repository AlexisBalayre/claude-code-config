//! The first script a worker's Bash call runs that no reviewer saw. Reviewed means byte for byte
//! the file at the same path in the main checkout, which the worker's sandbox cannot write (a ref
//! it can move), in a call whose other commands change nothing.

use crate::common::{agent_work, project_dir};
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
    piped: bool,
    /// Whether a redirect writes a file.
    writes: bool,
    input: Option<Word>,
    /// The text of a heredoc or here-string.
    text: Option<String>,
}

#[derive(Default)]
struct Parser {
    found: Vec<Simple>,
    function: bool,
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
            if ends {
                if let Some(done) = word.take() {
                    match redirect.take().as_deref() {
                        None => command.words.push(done),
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
                        self.function |=
                            !command.words.last().is_some_and(|w| w.text.ends_with('='));
                    }
                    depth += i32::from(c == '(') - i32::from(c == ')');
                    let pipe = c == '|' && chars.next_if_eq(&'|').is_none();
                    chars.next_if_eq(&'&');
                    for heredoc in &mut heredocs {
                        heredoc.command.get_or_insert(self.found.len());
                    }
                    if !command.words.is_empty() || command.writes {
                        self.found.push(std::mem::take(&mut command));
                        command.piped = pipe;
                    } else {
                        command.piped |= pipe;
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
                        // `$'...'` with no escape is its own text: the quote arm reads it next.
                        '$' if plain_quote(chars.clone()) => {}
                        '$' => self.dollar(chars, word),
                        _ => {
                            word.expands |= "*?[{".contains(c) || c == '~' && !started;
                            word.text.push(c);
                        }
                    }
                }
            }
        }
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
        while chars.peek().is_some() {
            let line: String = chars.by_ref().take_while(|c| *c != '\n').collect();
            if line.trim_start_matches('\t') == heredoc.end.text {
                break;
            }
            body.push_str(&line);
            body.push('\n');
        }
        if !heredoc.end.quoted {
            self.expanding(&mut body.chars().peekable(), None, &mut Word::default());
        }
        let command = heredoc.command.and_then(|at| self.found.get_mut(at));
        if let Some(command) = command {
            command.text = Some(body);
        }
    }
}

/// Whether a quoted string with no backslash starts here.
fn plain_quote(mut chars: Peekable<Chars>) -> bool {
    chars.next() == Some('\'') && chars.take_while(|c| *c != '\'').all(|c| c != '\\')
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
        Some(code) if inline => {
            runs.unnamed = code.expands && code.text.starts_with('$');
            runs.code = Some(code.text.clone());
        }
        Some(file) if !stdin => runs.files.push(file.clone()),
        _ => {
            runs.code = command.text.clone();
            runs.files.extend(command.input.clone());
            runs.unnamed = command.piped && command.input.is_none() && command.text.is_none();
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
            "alias" | "hash" => args.iter().any(|arg| arg.text.contains('=')),
            "function" => true,
            _ => false,
        }
}

struct Checkout {
    worktree: PathBuf,
    main: PathBuf,
    /// The directories the call may run in.
    dirs: Vec<PathBuf>,
    /// Whether a `cd` leads where the words do not say.
    lost: bool,
}

impl Checkout {
    fn enter(&mut self, args: &[Word]) {
        let target = match args {
            [target] if !target.expands => Path::new(&target.text),
            _ => {
                self.lost = true;
                return;
            }
        };
        // A shell searches CDPATH for any other target.
        let unsearched = target.is_absolute()
            || matches!(
                target.components().next(),
                Some(Component::CurDir | Component::ParentDir)
            );
        if !unsearched {
            self.lost = true;
            return;
        }
        let entered: Vec<PathBuf> = self.dirs.iter().map(|dir| dir.join(target)).collect();
        self.dirs.extend(entered);
    }

    /// Whether every file the word may name is the main checkout's own at that path.
    fn reviewed(&self, word: &Word) -> bool {
        if word.expands || self.lost && Path::new(&word.text).is_relative() {
            return false;
        }
        let files: Vec<PathBuf> = self
            .dirs
            .iter()
            .map(|dir| dir.join(&word.text))
            .filter(|path| path.exists())
            .collect();
        !files.is_empty()
            && files.iter().all(|file| {
                let Ok(real) = file.canonicalize() else {
                    return false;
                };
                let Ok(path) = real.strip_prefix(&self.worktree) else {
                    return false;
                };
                std::fs::read(&real)
                    .is_ok_and(|text| std::fs::read(self.main.join(path)).is_ok_and(|t| t == text))
            })
    }

    /// Whether a program run by this path is one the worker can have written, and so whether it
    /// needs a review: not a binary, unless another command of the call can rewrite it.
    fn written_script(&self, word: &Word, quiet: bool) -> bool {
        if word.text.starts_with("~/") {
            return false;
        }
        if word.expands || self.lost && Path::new(&word.text).is_relative() {
            return true;
        }
        let handoffs = agent_work(project_dir()).map(|work| work.join("handoffs"));
        self.dirs.iter().any(|dir| {
            let path = dir.join(&word.text);
            let real = path.canonicalize().unwrap_or(path);
            let writable = real.starts_with(&self.worktree)
                || ["/tmp", "/private/tmp"]
                    .iter()
                    .any(|tmp| real.starts_with(tmp))
                || handoffs.as_ref().is_some_and(|dir| real.starts_with(dir));
            // The sandbox refuses the worktree's `.claude`, wherever the worktree stands.
            let refused = real.starts_with(self.worktree.join(".claude"));
            writable && !refused && !(quiet && is_binary(&real))
        })
    }
}

fn is_binary(path: &Path) -> bool {
    let mut head = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(512).read_to_end(&mut head))
        .is_ok()
        && head.contains(&0)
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
    (parser.found, parser.function)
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
    let (found, mut function) = parse(command);
    let root = |dir: PathBuf| dir.canonicalize().unwrap_or(dir);
    let mut checkout = Checkout {
        worktree: root(project_dir().into()),
        // Set by the launcher, so no `.git` file the call can reach chooses the trunk's copy.
        // Unset, nothing is reviewed.
        main: std::env::var_os("AGENT_GIT_COMMON_DIR")
            .and_then(|common| Path::new(&common).parent().map(Path::to_owned))
            .unwrap_or_default(),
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
        let mut args = command.words.get(at + 1..).unwrap_or_default().to_vec();
        // `xargs` appends arguments it reads, which no word here names.
        if words[..at].iter().any(|word| word.ends_with("xargs")) {
            args.push(Word {
                text: "$".to_owned(),
                expands: true,
                quoted: false,
            });
        }
        let args = args.as_slice();
        if renames(&command.words, at, &name) {
            return Some(words.join(" "));
        }
        let mut quiet = changes_nothing(&command);
        let mut runs = Runs::default();
        match name.as_str() {
            "bash" | "sh" | "zsh" | "dash" | "ksh" => runs = shell(args, &command),
            "source" | "." => {
                let file = args.iter().find(|arg| arg.text != "--");
                runs.files.extend(file.cloned());
            }
            "eval" => {
                let code: Vec<&str> = args.iter().map(|arg| arg.text.as_str()).collect();
                runs.code = Some(code.join(" "));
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
            .cloned();
        if runs.unnamed {
            return Some(words.join(" "));
        }
        if let Some(code) = runs.code {
            let (inner, defines) = parse(&code);
            function |= defines;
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
    if function {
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
                || command.by_path.as_ref().is_some_and(|path| {
                    checkout.written_script(path, others == 0) && unreviewed(path)
                })
        })
        .map(|command| command.text)
}
