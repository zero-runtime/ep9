//! `util.parseEnv` and `process.loadEnvFile`: the text of a `.env` file (a port of `Dotenv::ParseContent`
//! of node's `src/node_dotenv.cc`, MIT: `THIRD-PARTY-LICENSE`, "Node.js").
//!
//! ```text
//!  KEY=value # comment      the text up to the comment, with no blanks at its ends
//!  export KEY=value         the same
//!  KEY="a\nb" 'c' `d`       up to the next quote of the same kind, also over lines; `\n` is a new line
//!                           between " only. What stands behind it on its line is dropped
//!  KEY="open                no quote closes it: the line as it is
//!  # comment, no `=`        dropped
//! ```
//!
//! The last line of a key counts. The keys come in the order of their bytes (node: a `std::map`).
#![deny(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic,
    clippy::unreachable
)]

use std::collections::BTreeMap;

use ep9_vm::{Args, Cx, ErrorKind, JsResult, Local};

use super::{arg_type_error, coded_error, fs, get, shared, string_arg};

/// The blanks of node's `trim_spaces`.
const BLANKS: [char; 3] = [' ', '\t', '\n'];

/// The text behind the first new line at or after `from`, or nothing.
fn after_line(text: &str, from: usize) -> &str {
    let rest = text.get(from..).unwrap_or_default();
    rest.split_once('\n').map_or("", |(_, rest)| rest)
}

/// The variables of the text of a `.env` file.
fn parse(text: &str) -> BTreeMap<String, String> {
    let text = text.replace('\r', "");
    let mut vars = BTreeMap::new();
    let mut rest = text.trim_matches(BLANKS);
    while let Some(first) = rest.chars().next() {
        if matches!(first, '\n' | '#') {
            rest = after_line(rest, 0);
            continue;
        }
        let Some(at) = rest.find(['=', '\n']) else {
            break;
        };
        let (key, value) = rest.split_at(at);
        if value.starts_with('\n') {
            // A line with no `=`.
            rest = value.trim_matches(BLANKS);
            continue;
        }
        let value = value.get(1..).unwrap_or_default();
        let key = key.trim_matches(BLANKS);
        if value.is_empty() || value.starts_with('\n') {
            vars.insert(key.to_string(), String::new());
            rest = value.get(1..).unwrap_or_default();
            continue;
        }
        if key.is_empty() {
            // The text behind a `=` with no key is a line of its own.
            rest = value.trim_matches(BLANKS);
            continue;
        }
        // (node: a key with no value keeps the word)
        let key = match key.strip_prefix("export ") {
            Some(key) => key.trim_matches(BLANKS),
            None => key,
        };
        let value = value.trim_matches(BLANKS);
        let quote = value
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\'' | '`'));
        let closed = quote.and_then(|q| Some((q, value.get(1..)?.find(q)?)));
        if let Some((quote, len)) = closed {
            let inner = value.get(1..=len).unwrap_or_default();
            let inner = match quote {
                '"' => inner.replace("\\n", "\n"),
                _ => inner.to_string(),
            };
            vars.insert(key.to_string(), inner);
            rest = after_line(value, len + 2);
            continue;
        }
        let line = value.lines().next().unwrap_or_default();
        let shown = match quote {
            Some(_) => line,
            None => line
                .split('#')
                .next()
                .unwrap_or_default()
                .trim_matches(BLANKS),
        };
        vars.insert(key.to_string(), shown.to_string());
        rest = after_line(value, 0).trim_matches(BLANKS);
    }
    vars
}

/// The variables of the text of a file of `--env-file`.
pub(crate) fn pairs(text: &str) -> Vec<(String, String)> {
    parse(text).into_iter().collect()
}

/// `util.parseEnv(content)`.
pub(super) fn parse_env<'s>(
    cx: &mut Cx<'s>,
    _this: Local<'s>,
    args: Args<'s>,
    _nt: Local<'s>,
) -> JsResult<Local<'s>> {
    let text = string_arg(cx, args.get(0), "content")?;
    let o = cx.new_object();
    for (key, value) in parse(&text) {
        let value = cx.new_string(&value)?;
        // (node sets it: the key `__proto__` with a text does nothing)
        cx.set(o, &*key, value, true)?;
    }
    Ok(o.into())
}

/// `process.loadEnvFile(path)`: sets the variables of the file (`.env`) that `process.env` does not have.
pub(super) fn load_env_file_with<'s>(
    cx: &mut Cx<'s>,
    k: Local<'s, ep9_vm::JsObject>,
    args: Args<'s>,
) -> JsResult<Local<'s>> {
    let path = args.get(0);
    let path = if path.is_undefined_or_null() {
        ".env".to_string()
    } else if path.is_string() {
        cx.to_rust_string(path)?
    } else if let Some((buffer, start, len)) = crate::web::buffer_source(cx, path)? {
        let mut bytes: Vec<u8> = Vec::new();
        cx.read_buffer_bytes(buffer, start, len, &mut bytes)?;
        String::from_utf8_lossy(&bytes).into_owned()
    } else if path.as_object().is_some() && cx.get_v(path, "href")?.is_string() {
        let url = get(cx, k, "node:url")?;
        let f = cx.get_v(url, "fileURLToPath")?;
        let path = cx.call(f, Local::undefined(), &[path])?;
        cx.to_rust_string(path)?
    } else {
        let want = "string or an instance of Buffer or URL";
        return Err(arg_type_error(cx, "path", want, path));
    };
    let at = shared(cx)?.proc.cwd.join(&path);
    // node: each error of the open is ENOENT.
    let Ok(file) = std::fs::File::open(&at) else {
        // (Windows: node shows the full path, but for the `.env` that nobody named)
        let shown = match std::path::absolute(&at) {
            Ok(full) if cfg!(windows) && !args.get(0).is_undefined_or_null() => {
                full.display().to_string()
            }
            _ => path,
        };
        return Err(fs::no_entry(cx, "open", &shown));
    };
    let mut bytes: Vec<u8> = Vec::new();
    if std::io::Read::read_to_end(&mut &file, &mut bytes).is_err() {
        let msg = format!("Contents of '{path}' should be a valid string.");
        return Err(coded_error(
            cx,
            ErrorKind::TypeError,
            &msg,
            "ERR_INVALID_ARG_TYPE",
        ));
    }
    let process = get(cx, k, "node:process")?;
    let env = cx.get_v(process, "env")?;
    if let Some(env) = env.as_object() {
        for (key, value) in parse(&String::from_utf8_lossy(&bytes)) {
            if cx.get(env, &*key)?.is_undefined() {
                let value = cx.new_string(&value)?;
                cx.set(env, &*key, value, true)?;
            }
        }
    }
    Ok(Local::undefined())
}

#[cfg(test)]
mod tests {
    use super::parse;

    fn shown(text: &str) -> String {
        format!("{:?}", parse(text))
    }

    #[test]
    fn the_forms_of_a_line() {
        for (text, want) in [
            ("", "{}"),
            ("A=1\r\nB=2\r\n", r#"{"A": "1", "B": "2"}"#),
            (" export  A = x y  # c\n#B=1\nC", r#"{"A": "x y"}"#),
            (
                "A=\"a\\nb\"x\nB='a\\nb'\nC=`a\"'`",
                r#"{"A": "a\nb", "B": "a\\nb", "C": "a\"'"}"#,
            ),
            (
                "A='a\nb'\nB=\"open\nC=1",
                r#"{"A": "a\nb", "B": "\"open", "C": "1"}"#,
            ),
            ("A=\nB=#x\nA=3=4", r#"{"A": "3=4", "B": ""}"#),
            ("A='", r#"{"A": "'"}"#),
        ] {
            assert_eq!(shown(text), want, "{text:?}");
        }
    }

    /// No text of 6 of these chars stops the parser or makes it run on.
    #[test]
    fn each_short_text_ends() {
        let chars = ['A', '=', '\n', '"', '#', ' ', '\''];
        for n in 0..chars.len().pow(6) {
            let mut left = n;
            let text = std::iter::from_fn(|| {
                let c = chars.get(left.checked_rem(chars.len())?).copied();
                left /= chars.len();
                c.filter(|_| left > 0)
            })
            .collect::<String>();
            assert!(parse(&text).len() < 4, "{text:?}");
        }
    }
}
