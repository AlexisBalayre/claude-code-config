//! The two shell forms a known read may hold beyond what `worker_reads::parse` reads: a `for`
//! loop over literals, and a `$(...)` inside double quotes. Each is rewritten to text `parse`
//! reads, so that every command in it is judged as if written out.

use regex_lite::Regex;

/// The most items one loop expands over, loops in one call, and bytes of expanded text.
const ITEMS: usize = 32;
const LOOPS: usize = 8;
const BYTES: usize = 20_000;
/// The most substitutions in one call.
const SUBSTITUTIONS: usize = 8;

/// The start of the marker that stands for a substitution once its text is taken out. A call that
/// holds it already is refused.
pub(crate) const MARK: &str = "SUBSTITUTION";

/// The marker of substitution `at`: `MARK`, its number and `END`.
fn marker(at: usize) -> String {
    format!("{MARK}{at}END")
}

/// The numbers of the substitutions whose markers `word` holds.
pub(crate) fn marked(word: &str) -> Vec<usize> {
    word.match_indices(MARK)
        .filter_map(|(at, _)| {
            let digits = word[at + MARK.len()..]
                .chars()
                .take_while(char::is_ascii_digit)
                .collect::<String>();
            word[at + MARK.len() + digits.len()..]
                .starts_with("END")
                .then(|| digits.parse().ok())?
        })
        .collect()
}

/// The call with each `for x in a b; do ...; done` written out as the commands it runs, one
/// copy of the body for each item with `$x` replaced. None when a loop cannot be written out:
/// `x` stands as a command word, the list is long, the text is too long once written out, the
/// loop's words are quoted or escaped, or its body holds `for`, `do` or `done`. Anything else a loop holds, a glob, an
/// expansion or a writing command, is left in the text for `parse` and the read check to refuse.
pub(crate) fn loops(call: &str) -> Option<String> {
    // The list holds plain words, so no quote, expansion or glob stands in it.
    let list = r"[A-Za-z0-9_./:@%+,-]+";
    let Ok(shape) = Regex::new(&format!(
        r"(?s)(^|[;&|\n])[ \t]*(for)[ \t]+([A-Za-z])[ \t]+in((?:[ \t]+{list})+)[ \t]*([;\n])[ \t\n]*(do)[ \t\n]+(.+?)[ \t]*([;\n])[ \t\n]*(done)([ \t\n;|&]|$)"
    )) else {
        return None;
    };
    // A word that opens or closes a loop, which a body may not hold: a loop in a loop would bind
    // its name again, and `$x` in it is the inner item.
    let Ok(keyword) = Regex::new(r"(^|[^A-Za-z0-9_./-])(for|do|done)([^A-Za-z0-9_./-]|$)") else {
        return None;
    };
    let mut text = call.to_owned();
    for _ in 0..LOOPS {
        let Some(found) = shape.captures(&text) else {
            return Some(text);
        };
        let group = |at: usize| found.get(at);
        let (Some(whole), Some(before), Some(var), Some(items), Some(body), Some(after)) =
            (group(0), group(1), group(3), group(4), group(7), group(10))
        else {
            return None;
        };
        // The words that shape the loop stand outside quotes and escapes, as the shell reads
        // them, and the quotes the body opens close in it. A `for` or `; done` inside a quoted
        // script word is text, and a quote in the body can hide the `done` the match took.
        let open = unquoted(&text)?;
        let structure = [1, 2, 5, 6, 8, 9, 10]
            .iter()
            .filter_map(|&at| group(at))
            .filter(|word| !word.as_str().is_empty());
        if !structure.into_iter().all(|word| open[word.start()]) || keyword.is_match(body.as_str())
        {
            return None;
        }
        let var = var.as_str().chars().next()?;
        let items: Vec<&str> = items.as_str().split_whitespace().collect();
        if items.len() > ITEMS {
            return None;
        }
        let copies = items
            .iter()
            .map(|item| bind(body.as_str(), var, item))
            .collect::<Option<Vec<String>>>()?;
        text = format!(
            "{}{}{}{}{}",
            &text[..whole.start()],
            before.as_str(),
            copies.join("; "),
            after.as_str(),
            &text[whole.end()..]
        );
        if text.len() > BYTES {
            return None;
        }
    }
    // A loop that is left stands as the words `for` and `done`, which no read check knows.
    Some(text)
}

/// For each byte of `text`, whether the shell reads it outside quotes and not escaped. None
/// when a quote is never closed, a backslash ends the text, or the text holds a backtick, a `$'`
/// or `$"` outside quotes, or a `$(` in double quotes that `closed` refuses.
fn unquoted(text: &str) -> Option<Vec<bool>> {
    let bytes = text.as_bytes();
    let mut open = vec![false; bytes.len()];
    let (mut single, mut double) = (false, false);
    let mut at = 0;
    while let Some(&c) = bytes.get(at) {
        if single {
            single = c != b'\'';
            at += 1;
        } else if c == b'\\' {
            at += 1 + text[at + 1..].chars().next()?.len_utf8();
        } else if c == b'`' {
            return None;
        } else if double {
            if c == b'"' {
                double = false;
                at += 1;
            } else if bytes[at..].starts_with(b"$(") {
                at += 2 + substitution_end(&text[at + 2..])?;
            } else {
                at += 1;
            }
        } else {
            match c {
                b'\'' => single = true,
                b'"' => double = true,
                b'$' if matches!(bytes.get(at + 1), Some(b'\'' | b'"')) => return None,
                _ => open[at] = true,
            }
            at += 1;
        }
    }
    (!single && !double).then_some(open)
}

/// How far a `$(` in double quotes runs past its opening, through its `)`: as `closed` reads it,
/// but a `$` before a letter is allowed, since a loop's `$x` there is bound before the check.
fn substitution_end(text: &str) -> Option<usize> {
    let mut single = false;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        match c {
            '\'' => single = !single,
            ')' if !single => return Some(at + 1),
            '$' if !single
                && chars
                    .peek()
                    .is_some_and(|(_, next)| next.is_ascii_alphabetic()) => {}
            '$' | '`' | '"' | '\\' | '(' if !single => return None,
            _ => {}
        }
    }
    None
}

/// `body` with `$var` put as `item` wherever the shell would expand it: outside single quotes
/// and ahead of a character that ends a name. None when it stands as the command word.
fn bind(body: &str, var: char, item: &str) -> Option<String> {
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::new();
    let mut at = 0;
    let (mut single, mut double, mut inner) = (false, false, false);
    // Whether no word of the command has ended yet, and whether one is open.
    let (mut first, mut open) = (true, false);
    while let Some(&c) = chars.get(at) {
        at += 1;
        if single {
            out.push(c);
            single = c != '\'';
            continue;
        }
        match c {
            '\\' => {
                out.push(c);
                out.extend(chars.get(at));
                at += 1;
                open = true;
            }
            '\'' if !double => {
                single = true;
                out.push(c);
                open = true;
            }
            // Inside `$(...)` the shell starts its quoting afresh, so a quote there is not the
            // one this scan tracks.
            '\'' if inner => return None,
            '$' if double && chars.get(at) == Some(&'(') => {
                inner = true;
                out.push(c);
            }
            ')' if inner => {
                inner = false;
                out.push(c);
            }
            '"' => {
                double = !double;
                out.push(c);
                open = true;
            }
            '$' if chars.get(at) == Some(&var)
                && chars
                    .get(at + 1)
                    .is_none_or(|next| " \t\n;|&\"/.,-)".contains(*next)) =>
            {
                if first {
                    return None;
                }
                out.push_str(item);
                at += 1;
                open = true;
            }
            ' ' | '\t' if !double => {
                out.push(c);
                if open {
                    first = false;
                    open = false;
                }
            }
            '\n' | ';' | '|' | '&' if !double => {
                out.push(c);
                first = true;
                open = false;
            }
            _ => {
                out.push(c);
                open = true;
            }
        }
    }
    Some(out)
}

/// The call with each `$(...)` inside double quotes taken out for a marker, and the text of each
/// one taken out. None when one holds a nested expansion, a backtick, a double quote, a
/// backslash or a `(`, or is never closed. An expansion outside double quotes stays, for
/// `parse` to refuse.
pub(crate) fn substitutions(call: &str) -> Option<(String, Vec<String>)> {
    if !call.contains("$(") {
        return Some((call.to_owned(), Vec::new()));
    }
    if call.contains(MARK) {
        return None;
    }
    let mut inner = Vec::new();
    let mut out = String::new();
    let mut rest = call;
    let (mut single, mut double) = (false, false);
    while let Some(c) = rest.chars().next() {
        if !single && double && rest.starts_with("$(") {
            let (text, after) = closed(&rest[2..])?;
            if inner.len() == SUBSTITUTIONS || text.trim().is_empty() {
                return None;
            }
            out.push_str(&marker(inner.len()));
            inner.push(text.to_owned());
            rest = after;
            continue;
        }
        rest = &rest[c.len_utf8()..];
        out.push(c);
        match c {
            '\\' if !single => {
                let next = rest.chars().next();
                out.extend(next);
                rest = &rest[next.map_or(0, char::len_utf8)..];
            }
            '\'' if !double => single = !single,
            '"' if !single => double = !double,
            _ => {}
        }
    }
    Some((out, inner))
}

/// The text of a `$(` up to its `)`, and what follows, when the text holds no nested form: a
/// `$`, backtick, `"`, backslash or `(` outside single quotes.
fn closed(text: &str) -> Option<(&str, &str)> {
    let mut single = false;
    for (at, c) in text.char_indices() {
        match c {
            '\'' => single = !single,
            ')' if !single => return Some((&text[..at], &text[at + 1..])),
            '$' | '`' | '"' | '\\' | '(' if !single => return None,
            _ => {}
        }
    }
    None
}
