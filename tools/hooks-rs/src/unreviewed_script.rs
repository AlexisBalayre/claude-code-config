//! The first script a worker's Bash call runs that no reviewer saw. Reviewed means byte for byte
//! the file at the same path in the main checkout (the file, not a ref: the worker can move a
//! ref), in a call whose other commands change nothing. A form this module does not read asks.
//! It is a checkpoint for the lead, not a sandbox: it is not the shell.

use crate::common::project_dir;
use crate::worker_permission::{command_word, inline_code};
use crate::worker_reads::read_only;
use std::collections::VecDeque;
use std::io::Read;
use std::iter::Peekable;
use std::path::{Component, Path, PathBuf};
use std::str::Chars;

/// Variables through which a name can come to run another file.
const RESOLVERS: [&str; 13] = [
    "PATH",
    "path",
    "FPATH",
    "fpath",
    "BASH_ENV",
    "ENV",
    "ZDOTDIR",
    "PS4",
    "BASH_CMDS",
    "BASH_ALIASES",
    "aliases",
    "functions",
    "commands",
];

/// The redirect operators the reader knows.
const OPERATORS: [&str; 10] = ["<", "<<", "<<-", "<<<", ">", ">>", ">|", ">&", "&>", "&>>"];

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
    /// Whether a redirect writes a file, and whether one appends to it.
    writes: bool,
    appends: bool,
    input: Option<Word>,
    /// The text of a heredoc or here-string.
    text: Option<String>,
}

#[derive(Default)]
struct Parser {
    found: Vec<Simple>,
    /// Whether the text holds a form the reader does not follow, which makes the whole call ask.
    asks: bool,
}

/// A heredoc whose body starts at the next newline.
struct Heredoc {
    command: Option<usize>,
    end: Word,
    /// Whether `<<-` opened it, which drops the tabs before the end line.
    strip: bool,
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
                None | Some(' ' | '\t' | '\n' | ';' | '&' | '|' | '(' | ')' | '<' | '>')
            );
            // A number glued to a redirect is its descriptor, no argument. A shell can read
            // another one than the reader would take for its input.
            if let (Some(redirect @ ('<' | '>')), Some(glued)) = (next, &word) {
                if !glued.quoted && glued.text.bytes().all(|c| c.is_ascii_digit()) {
                    let read: &[&str] = if redirect == '<' {
                        &["0"]
                    } else {
                        &["0", "1", "2"]
                    };
                    self.asks |= !read.contains(&glued.text.as_str());
                    word = None;
                } else {
                    // `{name}<file` opens a descriptor too.
                    self.asks |= glued.text.starts_with('{') && glued.text.ends_with('}');
                }
            }
            // A `(` glued to a glob holds a zsh qualifier, which can run code.
            self.asks |= next == Some('(')
                && word
                    .as_ref()
                    .is_some_and(|w| w.expands && !w.text.ends_with('='));
            if ends {
                if let Some(done) = word.take() {
                    self.asks |= subscripts_code(&done.text);
                    let operator = redirect.take();
                    // zsh reads every input a command has, one after the other.
                    self.asks |= operator.as_deref().is_some_and(|o| o.starts_with('<'))
                        && (command.input.is_some()
                            || command.text.is_some()
                            || heredocs.iter().any(|h| h.command.is_none()));
                    match operator.as_deref() {
                        None => {
                            let first = command
                                .words
                                .iter()
                                .all(|w| KEYWORDS.contains(&w.text.as_str()));
                            // zsh opens a block after `if x`, where bash sees an argument.
                            self.asks |= !done.quoted
                                && match done.text.as_str() {
                                    "{" | "}" => !first,
                                    "case" => first,
                                    "[[" => true,
                                    _ => false,
                                };
                            command.words.push(done);
                        }
                        Some("<<<") => command.text = Some(done.text),
                        Some(heredoc @ ("<<" | "<<-")) => heredocs.push(Heredoc {
                            command: None,
                            end: done,
                            strip: heredoc == "<<-",
                        }),
                        Some("<") => command.input = Some(done),
                        Some(other) => {
                            let descriptor = other.ends_with('&')
                                && done.text.bytes().all(|c| c.is_ascii_digit() || c == b'-');
                            let writes =
                                other.contains('>') && !descriptor && done.text != "/dev/null";
                            command.writes |= writes;
                            command.appends |= writes && other.contains(">>");
                        }
                    }
                }
            }
            let Some(c) = next else { break };
            match c {
                ' ' | '\t' => {}
                '\n' | ';' | '|' | '(' | ')' | '&' if !(c == '&' && chars.peek() == Some(&'>')) => {
                    if c == ')' && depth == 0 {
                        break;
                    }
                    // Arithmetic runs the code its values hold.
                    self.asks |= c == '(' && chars.peek() == Some(&'(');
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
                    self.asks |= !OPERATORS.contains(&op.as_str());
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
                        '`' => self.asks = true,
                        '$' if chars.peek() == Some(&'\'') => self.asks = true,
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
                '`' => self.asks = true,
                '$' => self.dollar(chars, word),
                c => word.text.push(c),
            }
        }
    }

    fn dollar(&mut self, chars: &mut Peekable<Chars>, word: &mut Word) {
        word.expands = true;
        word.text.push('$');
        // Past a plain name, `${...}` and `$~x` can run what a value holds.
        let mut ahead = chars.clone();
        self.asks |= match ahead.next() {
            Some('~' | '[') => true,
            Some('{') => ahead.find(|c| !(c.is_ascii_alphanumeric() || *c == '_')) != Some('}'),
            _ => false,
        };
        if chars.next_if_eq(&'(').is_some() {
            self.asks |= chars.peek() == Some(&'(');
            self.commands(chars);
        }
    }

    fn heredoc(&mut self, chars: &mut Peekable<Chars>, heredoc: Heredoc) {
        let mut body = String::new();
        let mut ended = false;
        while !ended && chars.peek().is_some() {
            let line: String = chars.by_ref().take_while(|c| *c != '\n').collect();
            let tabs = if heredoc.strip { "\t" } else { "" };
            ended = line.trim_start_matches(|c| tabs.contains(c)) == heredoc.end.text;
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

/// Whether the text holds a subscript that can run code as arithmetic: `a[$(cmd)]`, or an
/// assignment as `a[x]=1`, where the value of `x` is evaluated.
fn subscripts_code(text: &str) -> bool {
    let named = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices('[').any(|(at, _)| {
        let (name, rest) = (&text[..at], &text[at + 1..]);
        let (inner, after) = rest.split_once(']').unwrap_or((rest, ""));
        let assigns = name.chars().all(named)
            && (after.starts_with('=') || after.starts_with("+="))
            && !inner.bytes().all(|b| b.is_ascii_digit());
        name.ends_with(named) && (assigns || inner.contains("$(") || inner.contains('`'))
    })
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
fn shell(args: &[Word], command: &Simple, merged: bool) -> Runs {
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
            // A pipe adds to a redirected input in zsh, and `xargs` makes it arguments.
            runs.unnamed = merged || command.input.is_none() && command.text.is_none();
        }
    }
    runs
}

/// Whether the words make a name resolve to another file.
fn renames(words: &[Word], at: usize, name: &str) -> bool {
    let sets = |word: &Word| {
        word.text
            .split_once(['=', '['])
            .is_some_and(|(key, _)| RESOLVERS.contains(&key.strip_suffix('+').unwrap_or(key)))
    };
    let args = words.get(at + 1..).unwrap_or_default();
    words.iter().take(at + 1).any(sets)
        || match name {
            "export" | "readonly" => args.iter().any(sets),
            // `-n` makes a name stand for another, and `-i` runs a value as arithmetic.
            "typeset" | "declare" | "local" => args
                .iter()
                .any(|arg| sets(arg) || arg.text.starts_with('-') && arg.text.contains(['n', 'i'])),
            "read" | "for" | "select" | "printf" | "getopts" | "set" => args
                .iter()
                .any(|arg| RESOLVERS.contains(&arg.text.as_str())),
            "alias" => args.iter().any(|arg| arg.text.contains('=')),
            "hash" => !args.is_empty(),
            "function" | "mapfile" | "readarray" | "let" | "integer" => true,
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
            // A shell drops a `..` from the text before it follows links.
            [word] if !word.expands => Some(Path::new(&word.text)).filter(|target| {
                (target.is_absolute() || target.starts_with("."))
                    && !target.components().any(|part| part == Component::ParentDir)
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
        let files: Vec<PathBuf> = self.dirs.iter().map(|dir| dir.join(&word.text)).collect();
        // Each process has its own file under these.
        if files
            .iter()
            .any(|path| path.starts_with("/proc") || path.starts_with("/dev"))
        {
            return Vec::new();
        }
        files.into_iter().filter(|path| path.exists()).collect()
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
    let mut head = [0; 16];
    std::fs::File::open(path)
        .and_then(|mut file| file.read_exact(&mut head))
        .is_ok()
        && EXECUTABLES.iter().any(|magic| head.starts_with(magic))
        // A shell runs a file the kernel refuses as text unless a NUL precedes the first newline.
        && head[4..].iter().take_while(|b| **b != b'\n').any(|b| *b == 0)
}

/// Whether the command leaves every file as it was.
fn changes_nothing(command: &Simple) -> bool {
    let words: Vec<&str> = command
        .words
        .iter()
        .map(|word| word.text.as_str())
        .skip_while(|word| KEYWORDS.contains(word))
        .collect();
    !command.writes && (matches!(words.first(), None | Some(&"cd")) || read_only(&words))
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
    appends: bool,
    /// The files it runs as shell scripts.
    scripts: Vec<Word>,
    /// Its command word, when that is a path or an expansion.
    by_path: Option<Word>,
}

/// The part of the call that runs a script no reviewer saw, or that can make a name run one.
pub(crate) fn unreviewed_script(call: &str, cwd: &str) -> Option<String> {
    let (found, mut asks) = parse(call);
    asks |= call
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\n'));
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
        let (at, _, unlisted) = command_word(&words);
        let word = command.words.get(at);
        let name = word.map_or("", |word| {
            let name = word.text.trim_start_matches('=');
            name.rsplit('/').next().unwrap_or(name)
        });
        let name = name.to_ascii_lowercase();
        let args = command.words.get(at + 1..).unwrap_or_default();
        if unlisted || renames(&command.words, at, &name) {
            return Some(words.join(" "));
        }
        // `env -C` and `sudo -D` run the command somewhere else.
        if words[..at]
            .iter()
            .any(|word| ["-C", "-D", "--chdir"].iter().any(|o| word.starts_with(o)))
        {
            checkout.enter(&[]);
        }
        let mut quiet = changes_nothing(&command);
        let mut runs = Runs::default();
        match name.as_str() {
            "bash" | "sh" | "zsh" | "dash" | "ksh" => {
                let xargs = words[..at].iter().any(|word| word.ends_with("xargs"));
                runs = shell(args, &command, xargs || call.contains('|'));
            }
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
            appends: command.appends,
            scripts: runs.files,
            by_path,
        });
    }
    if asks {
        return Some(call.to_owned());
    }
    let writers = commands.iter().filter(|command| !command.quiet).count();
    commands
        .into_iter()
        .find(|command| {
            // Its own redirects do not count, as the shell opens them before it reads the
            // script, save one that appends to what it may still be reading.
            let others = writers - usize::from(!command.quiet && !command.appends);
            let unreviewed = |file: &Word| others > 0 || !checkout.reviewed(file);
            command.scripts.iter().any(unreviewed)
                || command
                    .by_path
                    .as_ref()
                    .is_some_and(|path| !checkout.binary(path, others == 0) && unreviewed(path))
        })
        .map(|command| command.text)
}
