//! The `.claude/settings.json` entries `init` asks for, added to the user's own text: nothing
//! already there is moved or changed.

use serde_json::{Map, Value};
use std::io::ErrorKind;

pub const PATH: &str = ".claude/settings.json";
const DENY: &str = include_str!("deny.json");
const SANDBOX: &str = include_str!("sandbox.json");

fn template(text: &str) -> Map<String, Value> {
    serde_json::from_str(text).expect("an embedded template is an object")
}

/// The file's text, `{}` for a missing one.
fn read() -> Result<String, String> {
    match std::fs::read_to_string(PATH) {
        Ok(text) => Ok(text),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok("{}\n".to_owned()),
        Err(error) => Err(format!("{PATH}: {error}")),
    }
}

fn object(text: &str) -> Result<Value, String> {
    match serde_json::from_str(text) {
        Ok(value @ Value::Object(_)) => Ok(value),
        Ok(_) => Err(format!("{PATH} is not a JSON object")),
        Err(error) => Err(format!("{PATH}: {error}")),
    }
}

/// The deny rules the file lacks.
pub fn missing_deny() -> Result<Vec<String>, String> {
    let have = object(&read()?)?;
    let have = have.pointer("/permissions/deny").and_then(Value::as_array);
    let want = template(DENY);
    let want = want["permissions"]["deny"].as_array().expect("a list");
    Ok(want
        .iter()
        .filter(|rule| !have.is_some_and(|have| have.contains(rule)))
        .filter_map(|rule| rule.as_str().map(str::to_owned))
        .collect())
}

/// The file with what it lacks added, `None` when it lacks nothing, and each value of the user's
/// that differs from the one asked for and stays.
pub fn merged(sandbox: bool) -> Result<(Option<String>, Vec<String>), String> {
    let mut want = template(DENY);
    if sandbox {
        want.extend(template(SANDBOX));
    }
    let before = read()?;
    let mut text = before.clone();
    let mut kept = Vec::new();
    add(
        &mut text,
        &object(&before)?,
        &want,
        &mut Vec::new(),
        &mut kept,
    )?;
    // A repeated key would take the addition into a copy nothing reads.
    let mut again = text.clone();
    let after = object(&text)?;
    add(&mut again, &after, &want, &mut Vec::new(), &mut Vec::new())?;
    if again != text {
        return Err(format!("{PATH} repeats a key: remove the copy, then rerun"));
    }
    Ok(((text != before).then_some(text), kept))
}

/// Add to `text` what `want` holds and `have`, the object at `keys`, lacks.
fn add(
    text: &mut String,
    have: &Value,
    want: &Map<String, Value>,
    keys: &mut Vec<String>,
    kept: &mut Vec<String>,
) -> Result<(), String> {
    for (key, wanted) in want {
        let name = [&keys[..], std::slice::from_ref(key)].concat().join(".");
        match (have.get(key), wanted) {
            (None, _) => {
                let member = format!("{}: {wanted:#}", Value::from(key.as_str()));
                append(text, keys, &member)?;
            }
            (Some(have @ Value::Object(_)), Value::Object(want)) => {
                keys.push(key.clone());
                add(text, have, want, keys, kept)?;
                keys.pop();
            }
            (Some(Value::Array(have)), Value::Array(want)) => {
                keys.push(key.clone());
                for item in want.iter().filter(|item| !have.contains(item)) {
                    append(text, keys, &item.to_string())?;
                }
                keys.pop();
            }
            (Some(_), Value::Object(_)) => return Err(format!("{PATH}: {name} is not an object")),
            (Some(_), Value::Array(_)) => return Err(format!("{PATH}: {name} is not a list")),
            (Some(have), _) if have != wanted => {
                kept.push(format!("{name} {have}, the block asks {wanted}"));
            }
            _ => {}
        }
    }
    Ok(())
}

/// The value that starts `text` at `from`, and where it ends.
fn value_at(text: &str, from: usize) -> Option<(Value, usize)> {
    let mut values = serde_json::Deserializer::from_str(&text[from..]).into_iter::<Value>();
    let value = values.next()?.ok()?;
    Some((value, from + values.byte_offset()))
}

fn skip(text: &str, from: usize, separator: char) -> usize {
    let rest = &text[from..];
    let left = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == separator);
    text.len() - left.len()
}

/// Where the value at `keys` starts and ends.
fn span(text: &str, keys: &[String]) -> Option<(usize, usize)> {
    let mut start = skip(text, 0, ' ');
    for key in keys {
        let mut at = start + 1;
        start = loop {
            // Fails at the closing brace.
            let (name, end) = value_at(text, skip(text, at, ','))?;
            let value = skip(text, end, ':');
            if name.as_str() == Some(key) {
                break value;
            }
            at = value_at(text, value)?.1;
        };
    }
    Some((start, value_at(text, start)?.1))
}

/// Put `item` last in the object or list at `keys`, one level deeper than it.
fn append(text: &mut String, keys: &[String], item: &str) -> Result<(), String> {
    let (open, end) = span(text, keys).ok_or_else(|| format!("{PATH}: cannot add to it"))?;
    let close = end - 1;
    let last = text[..close].trim_end().len();
    let comma = if last == open + 1 { "" } else { "," };
    let closing = "  ".repeat(keys.len());
    let item = item.replace('\n', &format!("\n{closing}  "));
    text.replace_range(
        last..close,
        &format!("{comma}\n{closing}  {item}\n{closing}"),
    );
    Ok(())
}
