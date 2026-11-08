//! `!secret` resolution (spike question 3).
//!
//! serde-saphyr has no hook that lets a tag be replaced by a value from elsewhere, so this is a
//! text pre-pass: every `!secret name` becomes the YAML-quoted value from `secrets.yaml`. The
//! value is always written on the same line, so line numbers in later errors stay right (columns
//! on that one line can shift).
//!
//! Known limit: the scan is line-based and understands quotes and `#` comments, but not block
//! scalars (`|` / `>`): a literal `!secret x` inside one would be substituted too.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::model::ConfigError;

/// The loaded `secrets.yaml`.
#[derive(Debug, Default)]
pub struct Secrets {
    path: PathBuf,
    present: bool,
    /// name -> YAML text to splice in.
    rendered: BTreeMap<String, String>,
    /// Plain values to scrub from messages, longest first.
    redact: Vec<String>,
}

impl Secrets {
    /// Reads `<dir>/secrets.yaml` (optional). Problems are pushed to `errors`; the messages never
    /// contain values.
    pub fn load(dir: &Path, errors: &mut Vec<ConfigError>) -> Secrets {
        let path = dir.join("secrets.yaml");
        let mut out = Secrets {
            path: path.clone(),
            ..Secrets::default()
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return out,
            Err(e) => {
                errors.push(err(&path, None, None, format!("cannot read file: {e}")));
                return out;
            }
        };
        out.present = true;
        if text.trim().is_empty() {
            return out;
        }
        // Parse errors are syntax errors; keep the message but never the source snippet.
        let map: BTreeMap<String, serde_json::Value> = match serde_saphyr::from_str(&text) {
            Ok(m) => m,
            Err(e) => {
                errors.push(crate::load::yaml_error(&path, &e, &[]));
                return out;
            }
        };
        for (name, value) in map {
            let (rendered, plain) = match value {
                serde_json::Value::String(s) => (serde_json::to_string(&s), Some(s)),
                serde_json::Value::Number(n) => (Ok(n.to_string()), Some(n.to_string())),
                serde_json::Value::Bool(b) => (Ok(b.to_string()), None),
                _ => {
                    errors.push(err(
                        &path,
                        find_line(&text, &name),
                        None,
                        format!("secret `{name}` must be a string, number or boolean"),
                    ));
                    continue;
                }
            };
            // Serializing a string cannot fail; if it somehow does, skip rather than panic.
            if let Ok(r) = rendered {
                out.rendered.insert(name, r);
            }
            if let Some(p) = plain.filter(|p| !p.is_empty()) {
                out.redact.push(p);
            }
        }
        out.redact.sort_by_key(|s| std::cmp::Reverse(s.len()));
        out
    }

    /// Replaces every `!secret name` in `text`. Unknown names are pushed to `errors` (naming the
    /// secret, `path` and line); then `None` is returned so the caller skips parsing.
    pub fn substitute(
        &self,
        text: &str,
        path: &Path,
        errors: &mut Vec<ConfigError>,
    ) -> Option<String> {
        let mut out = String::with_capacity(text.len());
        let mut ok = true;
        for (idx, line) in text.split_inclusive('\n').enumerate() {
            let chars: Vec<char> = line.chars().collect();
            let mut i = 0;
            let mut quote: Option<char> = None;
            while i < chars.len() {
                let c = chars[i];
                match quote {
                    Some(q) => {
                        if c == '\\' && q == '"' {
                            out.push(c);
                            i += 1;
                            if i < chars.len() {
                                out.push(chars[i]);
                                i += 1;
                            }
                            continue;
                        }
                        if c == q {
                            quote = None;
                        }
                    }
                    None => {
                        let at_word_start = i == 0 || chars[i - 1].is_whitespace();
                        let at_value_start = at_word_start || "[{,'".contains(prev(&chars, i));
                        if c == '#' && at_word_start {
                            out.extend(&chars[i..]);
                            break;
                        }
                        if (c == '"' || c == '\'') && at_value_start {
                            quote = Some(c);
                        } else if c == '!' && at_value_start && starts_with(&chars[i..], "!secret")
                        {
                            let mut j = i + "!secret".len();
                            if j < chars.len() && chars[j].is_whitespace() {
                                while j < chars.len() && chars[j] == ' ' {
                                    j += 1;
                                }
                                let start = j;
                                while j < chars.len()
                                    && !chars[j].is_whitespace()
                                    && !",]}#".contains(chars[j])
                                {
                                    j += 1;
                                }
                                let name: String = chars[start..j].iter().collect();
                                match self.rendered.get(&name) {
                                    Some(v) if !name.is_empty() => out.push_str(v),
                                    _ => {
                                        ok = false;
                                        errors.push(err(
                                            path,
                                            Some(idx + 1),
                                            Some(i + 1),
                                            self.missing_message(&name),
                                        ));
                                    }
                                }
                                i = j;
                                continue;
                            }
                        }
                    }
                }
                out.push(c);
                i += 1;
            }
        }
        ok.then_some(out)
    }

    /// Replaces every known secret value in `msg` with `<secret>`.
    pub fn redact(&self, msg: &str) -> String {
        let mut m = msg.to_string();
        for v in &self.redact {
            m = m.replace(v.as_str(), "<secret>");
        }
        m
    }

    /// The values to scrub, for callers that build their own messages.
    pub fn redactions(&self) -> &[String] {
        &self.redact
    }

    fn missing_message(&self, name: &str) -> String {
        if name.is_empty() {
            "`!secret` needs a name".to_string()
        } else if self.present {
            format!("secret `{name}` is not defined in {}", self.path.display())
        } else {
            format!(
                "secret `{name}` is used but {} does not exist",
                self.path.display()
            )
        }
    }
}

fn prev(chars: &[char], i: usize) -> char {
    chars[i - 1]
}

fn starts_with(chars: &[char], s: &str) -> bool {
    s.chars().enumerate().all(|(k, c)| chars.get(k) == Some(&c))
}

fn err(path: &Path, line: Option<usize>, column: Option<usize>, message: String) -> ConfigError {
    ConfigError {
        path: path.to_path_buf(),
        line,
        column,
        message,
    }
}

/// 1-based line of the first line that starts with `key:` (after optional `- `).
pub(crate) fn find_line(text: &str, key: &str) -> Option<usize> {
    text.lines()
        .position(|l| {
            let t = l.trim_start();
            let t = t.strip_prefix("- ").unwrap_or(t).trim_start();
            t.strip_prefix(key).is_some_and(|r| r.starts_with(':'))
        })
        .map(|i| i + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secrets(yaml: &str) -> Secrets {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("secrets.yaml"), yaml).unwrap();
        let mut errs = Vec::new();
        let s = Secrets::load(dir.path(), &mut errs);
        assert!(errs.is_empty(), "{errs:?}");
        s
    }

    #[test]
    fn substitutes_and_keeps_lines() {
        let s = secrets("topic: my-topic\nport: 8080\n");
        let mut errs = Vec::new();
        let text = "a: 1\nb: !secret topic\nc: [!secret port, x]\n";
        let out = s.substitute(text, Path::new("f.yaml"), &mut errs).unwrap();
        assert_eq!(out, "a: 1\nb: \"my-topic\"\nc: [8080, x]\n");
    }

    #[test]
    fn ignores_quotes_and_comments() {
        let s = secrets("k: v\n");
        let mut errs = Vec::new();
        let text =
            "a: \"!secret nope\"\nb: x # !secret nope\n# !secret nope\nc: 'it''s !secret nope'\n";
        let out = s.substitute(text, Path::new("f.yaml"), &mut errs).unwrap();
        assert_eq!(out, text);
    }

    #[test]
    fn missing_secret_names_secret_and_line() {
        let s = secrets("k: v\n");
        let mut errs = Vec::new();
        assert!(
            s.substitute("a: 1\nb: !secret nope\n", Path::new("f.yaml"), &mut errs)
                .is_none()
        );
        assert_eq!(errs.len(), 1);
        assert_eq!(errs[0].line, Some(2));
        assert!(errs[0].message.contains("`nope`"));
    }

    #[test]
    fn quoting_survives_special_characters() {
        let s = secrets("k: \"a: b # \\\"c\\\" \\\\ d\"\n");
        let mut errs = Vec::new();
        let out = s
            .substitute("x: !secret k\n", Path::new("f.yaml"), &mut errs)
            .unwrap();
        let v: BTreeMap<String, String> = serde_saphyr::from_str(&out).unwrap();
        assert_eq!(v["x"], "a: b # \"c\" \\ d");
    }

    #[test]
    fn redact_scrubs_values() {
        let s = secrets("k: hunter2\n");
        assert_eq!(
            s.redact("bad value hunter2 here"),
            "bad value <secret> here"
        );
    }
}
