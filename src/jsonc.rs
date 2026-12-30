//! A small JSONC parser with byte spans, used to patch `jsconfig.json` /
//! `tsconfig.json` without losing comments, formatting or trailing commas.

use serde_json::Value;

/// A key/value pair inside an object, with the key's byte span.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub key: String,
    pub key_span: (usize, usize),
    pub value: Node,
}

/// An object's brace offsets and its parsed members.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ObjectInfo {
    pub open: usize,
    pub close: usize,
    pub members: Vec<Member>,
}

/// A JSON value together with its byte span in the original text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub value: Value,
    pub span: (usize, usize),
    pub object: Option<ObjectInfo>,
}

impl Node {
    /// Looks up a direct member of an object by key.
    pub fn member(&self, key: &str) -> Option<&Member> {
        self.object.as_ref()?.members.iter().find(|m| m.key == key)
    }

    /// Returns the string value of a direct member, when it is a string.
    pub fn string_member(&self, key: &str) -> Option<&str> {
        self.member(key)?.value.value.as_str()
    }
}

/// A desired compiler option or top-level entry.
#[derive(Clone, Debug)]
pub struct Entry {
    pub key: &'static str,
    pub value: Value,
    /// Merge this object value into an existing object of the same key instead
    /// of replacing the whole object (used for `compilerOptions.paths`).
    pub merge: bool,
}

impl Entry {
    pub fn new(key: &'static str, value: Value) -> Self {
        Self {
            key,
            value,
            merge: false,
        }
    }

    pub fn merge(key: &'static str, value: Value) -> Self {
        Self {
            key,
            value,
            merge: true,
        }
    }
}

/// Parses JSON with `//` and `/* */` comments and trailing commas.
pub fn parse(src: &str) -> Result<Node, String> {
    let mut parser = Parser {
        src,
        pos: src.strip_prefix('\u{feff}').map_or(0, |_| 3),
    };
    let node = parser.parse_value()?;
    parser.skip_trivia();
    if parser.pos != src.len() {
        return Err(format!("unexpected trailing text at byte {}", parser.pos));
    }
    Ok(node)
}

/// Returns the parsed root object, or an error when the text is not an object.
pub fn parse_object(src: &str) -> Result<Node, String> {
    let node = parse(src)?;
    if !node.value.is_object() {
        return Err("expected a JSON object".into());
    }
    Ok(node)
}

struct Parser<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> Parser<'a> {
    fn skip_trivia(&mut self) {
        loop {
            let rest = &self.src[self.pos..];
            let trimmed = rest.trim_start_matches(|c: char| c.is_whitespace());
            if trimmed.len() != rest.len() {
                self.pos = self.src.len() - trimmed.len();
                continue;
            }
            if trimmed.starts_with("//") {
                let len = trimmed.find('\n').unwrap_or(trimmed.len());
                self.pos += len;
                continue;
            }
            if trimmed.starts_with("/*") {
                let len = trimmed.find("*/").map_or(trimmed.len(), |i| i + 2);
                self.pos += len;
                continue;
            }
            return;
        }
    }

    fn peek(&mut self) -> Option<char> {
        self.skip_trivia();
        self.src[self.pos..].chars().next()
    }

    fn expect(&mut self, expected: char) -> Result<(), String> {
        if self.peek() == Some(expected) {
            self.pos += expected.len_utf8();
            Ok(())
        } else {
            Err(format!("expected `{expected}` at byte {}", self.pos))
        }
    }

    fn parse_value(&mut self) -> Result<Node, String> {
        self.skip_trivia();
        let start = self.pos;
        let Some(c) = self.src[self.pos..].chars().next() else {
            return Err("unexpected end of JSON".into());
        };
        let (value, object) = match c {
            '{' => {
                let (value, info) = self.parse_object_value()?;
                (value, Some(info))
            }
            '[' => (self.parse_array_value()?, None),
            '"' => (self.parse_string_value()?, None),
            '-' | '0'..='9' => (self.parse_number_value()?, None),
            't' | 'f' | 'n' => (self.parse_literal_value()?, None),
            _ => return Err(format!("unexpected character `{c}` at byte {start}")),
        };
        Ok(Node {
            value,
            span: (start, self.pos),
            object,
        })
    }

    fn parse_object_value(&mut self) -> Result<(Value, ObjectInfo), String> {
        let open = self.pos;
        self.expect('{')?;
        let mut members = Vec::new();
        loop {
            match self.peek() {
                Some('}') => break,
                None => return Err("unterminated object".into()),
                Some('"') => {}
                Some(c) => {
                    return Err(format!(
                        "expected a property name, found `{c}` at byte {}",
                        self.pos
                    ));
                }
            }
            let key_start = self.pos;
            let key = self.parse_string()?;
            let key_span = (key_start, self.pos);
            self.expect(':')?;
            let value = self.parse_value()?;
            members.push(Member {
                key,
                key_span,
                value,
            });
            match self.peek() {
                Some(',') => self.pos += 1,
                Some('}') => break,
                None => return Err("unterminated object".into()),
                Some(c) => {
                    return Err(format!(
                        "expected `,` or `}}`, found `{c}` at byte {}",
                        self.pos
                    ));
                }
            }
        }
        let close = self.pos;
        self.expect('}')?;
        let mut map = serde_json::Map::new();
        for member in &members {
            map.insert(member.key.clone(), member.value.value.clone());
        }
        Ok((
            Value::Object(map),
            ObjectInfo {
                open,
                close,
                members,
            },
        ))
    }

    fn parse_array_value(&mut self) -> Result<Value, String> {
        self.expect('[')?;
        let mut items = Vec::new();
        loop {
            match self.peek() {
                Some(']') => break,
                None => return Err("unterminated array".into()),
                _ => {}
            }
            items.push(self.parse_value()?.value);
            match self.peek() {
                Some(',') => self.pos += 1,
                Some(']') => break,
                None => return Err("unterminated array".into()),
                Some(c) => {
                    return Err(format!(
                        "expected `,` or `]`, found `{c}` at byte {}",
                        self.pos
                    ));
                }
            }
        }
        self.expect(']')?;
        Ok(Value::Array(items))
    }

    fn parse_string_value(&mut self) -> Result<Value, String> {
        let value = self.parse_string()?;
        Ok(Value::String(value))
    }

    fn parse_string(&mut self) -> Result<String, String> {
        let start = self.pos;
        self.expect('"')?;
        let mut escaped = false;
        while self.pos < self.src.len() {
            let c = self.src[self.pos..].chars().next().unwrap();
            self.pos += c.len_utf8();
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                return serde_json::from_str::<String>(&self.src[start..self.pos])
                    .map_err(|e| e.to_string());
            }
        }
        Err("unterminated string".into())
    }

    fn parse_number_value(&mut self) -> Result<Value, String> {
        let start = self.pos;
        while self.pos < self.src.len() {
            let c = self.src.as_bytes()[self.pos];
            if c.is_ascii_digit() || matches!(c, b'-' | b'+' | b'.' | b'e' | b'E') {
                self.pos += 1;
            } else {
                break;
            }
        }
        serde_json::from_str::<Value>(&self.src[start..self.pos])
            .map_err(|e| format!("invalid number: {e}"))
    }

    fn parse_literal_value(&mut self) -> Result<Value, String> {
        let start = self.pos;
        for literal in ["true", "false", "null"] {
            if self.src[self.pos..].starts_with(literal) {
                self.pos += literal.len();
                return serde_json::from_str::<Value>(literal).map_err(|e| e.to_string());
            }
        }
        Err(format!("invalid literal at byte {start}"))
    }
}

/// Applies `entries` to the object named `section` in a JSONC document.
///
/// When `section` is `None` the entries are applied to the root object. If the
/// section does not exist it is created. Unrelated keys, comments, whitespace
/// and trailing commas are preserved.
pub fn patch_object(src: &str, section: Option<&str>, entries: &[Entry]) -> Result<String, String> {
    if entries.is_empty() {
        return Ok(src.to_owned());
    }
    let root = parse_object(src)?;
    let root_info = root.object.as_ref().unwrap();
    let mut edits = Vec::new();
    match section {
        None => edits_for_object(src, root_info, entries, &mut edits),
        Some(name) => match root.member(name) {
            Some(member) if member.value.value.is_object() => {
                edits_for_object(
                    src,
                    member.value.object.as_ref().unwrap(),
                    entries,
                    &mut edits,
                );
            }
            Some(member) => {
                let mut map = serde_json::Map::new();
                for entry in entries {
                    map.insert(entry.key.to_owned(), entry.value.clone());
                }
                edits.push(Edit {
                    start: member.value.span.0,
                    end: member.value.span.1,
                    text: serde_json::to_string(&Value::Object(map)).map_err(|e| e.to_string())?,
                });
            }
            None => {
                let indent = line_indent(src, root_info.open);
                let child_indent = format!("{indent}  ");
                let mut body = String::new();
                for (index, entry) in entries.iter().enumerate() {
                    if index > 0 {
                        body.push_str(",\n");
                    }
                    body.push_str(&child_indent);
                    body.push_str(&format!("\"{}\": {}", entry.key, json(&entry.value)?));
                }
                let text = format!("\n{indent}\"{name}\": {{\n{body}\n{indent}}}");
                let close = root_info.close;
                let prefix = if root_info.members.is_empty() {
                    ""
                } else {
                    ","
                };
                edits.push(Edit {
                    start: close,
                    end: close,
                    text: format!("{prefix}{text}"),
                });
            }
        },
    }
    apply_edits(src, edits)
}

/// Removes named members from `section` (or the root object when `None`),
/// preserving all other members, comments and formatting.
pub fn remove_members(src: &str, section: Option<&str>, keys: &[&str]) -> Result<String, String> {
    if keys.is_empty() {
        return Ok(src.to_owned());
    }
    let root = parse_object(src)?;
    let object = match section {
        None => root.object.as_ref().unwrap(),
        Some(name) => match root.member(name) {
            Some(member) => member
                .value
                .object
                .as_ref()
                .ok_or_else(|| format!("`{name}` is not an object"))?,
            None => return Ok(src.to_owned()),
        },
    };
    let mut edits = Vec::new();
    for (index, member) in object.members.iter().enumerate() {
        if !keys.contains(&member.key.as_str()) {
            continue;
        }
        let after = skip_trivia(src, member.value.span.1);
        if src[after..].starts_with(',') {
            edits.push(Edit {
                start: member.key_span.0,
                end: after + 1,
                text: String::new(),
            });
        } else if index > 0 {
            let before = skip_trivia_backwards(src, object.members[index - 1].value.span.1);
            if src[before..].starts_with(',') {
                edits.push(Edit {
                    start: before,
                    end: member.value.span.1,
                    text: String::new(),
                });
            }
        } else if object.members.len() == 1 {
            edits.push(Edit {
                start: object.open + 1,
                end: object.close,
                text: String::new(),
            });
        }
    }
    apply_edits(src, edits)
}

/// Skips whitespace and `//` / `/* */` comments starting at `pos`.
fn skip_trivia(src: &str, mut pos: usize) -> usize {
    loop {
        let rest = &src[pos..];
        let trimmed = rest.trim_start_matches(|c: char| c.is_whitespace());
        let next = src.len() - trimmed.len();
        if next != pos {
            pos = next;
            continue;
        }
        if trimmed.starts_with("//") {
            pos += trimmed.find('\n').unwrap_or(trimmed.len());
            continue;
        }
        if trimmed.starts_with("/*") {
            pos += trimmed.find("*/").map_or(trimmed.len(), |i| i + 2);
            continue;
        }
        return pos;
    }
}

fn skip_trivia_backwards(src: &str, mut pos: usize) -> usize {
    while pos > 0 && src.as_bytes()[pos - 1].is_ascii_whitespace() {
        pos -= 1;
    }
    pos
}

#[derive(Clone, Debug)]
struct Edit {
    start: usize,
    end: usize,
    text: String,
}

fn edits_for_object(src: &str, object: &ObjectInfo, entries: &[Entry], edits: &mut Vec<Edit>) {
    let indent = line_indent(src, object.open);
    let child_indent = object.members.first().map_or_else(
        || format!("{indent}  "),
        |m| line_indent(src, m.key_span.0).to_owned(),
    );

    let mut missing = Vec::new();
    for entry in entries {
        let rendered = match object.members.iter().find(|m| m.key == entry.key) {
            Some(member) => {
                let value = if entry.merge {
                    match (&member.value.value, &entry.value) {
                        (Value::Object(existing), Value::Object(desired)) => {
                            let mut merged = existing.clone();
                            for (k, v) in desired {
                                merged.insert(k.clone(), v.clone());
                            }
                            Value::Object(merged)
                        }
                        _ => entry.value.clone(),
                    }
                } else {
                    entry.value.clone()
                };
                if member.value.value == value {
                    continue;
                }
                match json(&value) {
                    Ok(text) => Some(Edit {
                        start: member.value.span.0,
                        end: member.value.span.1,
                        text,
                    }),
                    Err(_) => continue,
                }
            }
            None => {
                missing.push(entry);
                None
            }
        };
        if let Some(edit) = rendered {
            edits.push(edit);
        }
    }

    if !missing.is_empty() {
        let separator = if object.members.is_empty() { "" } else { "," };
        let mut text = String::new();
        for entry in missing {
            if let Ok(value) = json(&entry.value) {
                text.push_str(&format!(
                    "\n{child_indent}\"{}\": {value}{separator}",
                    entry.key
                ));
            }
        }
        if object.members.is_empty() {
            text.push_str(&format!("\n{indent}"));
        }
        edits.push(Edit {
            start: object.open + 1,
            end: object.open + 1,
            text,
        });
    }
}

fn json(value: &Value) -> Result<String, String> {
    serde_json::to_string(value).map_err(|e| e.to_string())
}

fn line_indent(src: &str, at: usize) -> String {
    let start = src[..at].rfind('\n').map_or(0, |i| i + 1);
    src[start..at]
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect()
}

fn apply_edits(src: &str, mut edits: Vec<Edit>) -> Result<String, String> {
    edits.sort_by(|a, b| b.start.cmp(&a.start).then(b.end.cmp(&a.end)));
    let mut result = src.to_owned();
    for edit in edits {
        if edit.start > result.len() || edit.end > result.len() || edit.start > edit.end {
            return Err("overlapping or out-of-range edits".into());
        }
        result.replace_range(edit.start..edit.end, &edit.text);
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_jsonc_with_comments_and_trailing_commas() {
        let src = r#"{
            // Vue 2 config
            "compilerOptions": {
                /* main option */
                "allowJs": true,
            },
            "include": ["src/**/*"],
        }"#;
        let root = parse_object(src).unwrap();
        assert_eq!(root.string_member("include"), None);
        let options = &root.member("compilerOptions").unwrap().value;
        assert_eq!(options.member("allowJs").unwrap().value.value, json!(true));
    }

    #[test]
    fn inserts_missing_options_preserving_comments_and_trailing_commas() {
        let src =
            "{\n  // Vue CLI generated\n  \"compilerOptions\": {\n    \"allowJs\": true,\n  },\n}";
        let out = patch_object(
            src,
            Some("compilerOptions"),
            &[
                Entry::new("strictFunctionTypes", json!(true)),
                Entry::new("target", json!("esnext")),
            ],
        )
        .unwrap();
        assert!(out.contains("// Vue CLI generated"));
        assert!(out.contains("\"allowJs\": true,"));
        let root = parse_object(&out).unwrap();
        let options = &root.member("compilerOptions").unwrap().value;
        assert_eq!(options.string_member("target"), Some("esnext"));
        assert_eq!(
            options.member("strictFunctionTypes").unwrap().value.value,
            json!(true)
        );
    }

    #[test]
    fn replaces_wrong_value_in_place() {
        let src = r#"{"compilerOptions": {"strictFunctionTypes": false /* off */}}"#;
        let out = patch_object(
            src,
            Some("compilerOptions"),
            &[Entry::new("strictFunctionTypes", json!(true))],
        )
        .unwrap();
        assert_eq!(
            out,
            r#"{"compilerOptions": {"strictFunctionTypes": true /* off */}}"#
        );
    }

    #[test]
    fn creates_missing_section() {
        let src = "{\n  \"include\": [\"src/**/*\"]\n}";
        let out = patch_object(
            src,
            Some("compilerOptions"),
            &[Entry::new("strictFunctionTypes", json!(true))],
        )
        .unwrap();
        let root = parse_object(&out).unwrap();
        assert_eq!(
            root.member("compilerOptions")
                .unwrap()
                .value
                .member("strictFunctionTypes")
                .unwrap()
                .value
                .value,
            json!(true)
        );
        assert!(root.member("include").is_some());
    }

    #[test]
    fn merges_paths_without_dropping_existing_aliases() {
        let src = r#"{"compilerOptions": {"paths": {"@components/*": ["src/components/*"]}}}"#;
        let out = patch_object(
            src,
            Some("compilerOptions"),
            &[Entry::merge("paths", json!({"@/*": ["src/*"]}))],
        )
        .unwrap();
        let root = parse_object(&out).unwrap();
        let paths = &root
            .member("compilerOptions")
            .unwrap()
            .value
            .member("paths")
            .unwrap()
            .value
            .value;
        assert_eq!(paths["@/*"], json!(["src/*"]));
        assert_eq!(paths["@components/*"], json!(["src/components/*"]));
    }

    #[test]
    fn empty_object_is_valid_after_patching() {
        let out = patch_object(
            "{}",
            Some("compilerOptions"),
            &[Entry::new("strictFunctionTypes", json!(true))],
        )
        .unwrap();
        assert_eq!(
            parse_object(&out)
                .unwrap()
                .member("compilerOptions")
                .unwrap()
                .value
                .member("strictFunctionTypes")
                .unwrap()
                .value
                .value,
            json!(true)
        );
    }

    #[test]
    fn removes_members_while_keeping_comments_and_other_keys() {
        let src = "{\n  \"vueCompilerOptions\": {\n    \"target\": 2.7,\n    // compat is only for < 2.7\n    \"experimentalCompatMode\": 2,\n  }\n}";
        let out =
            remove_members(src, Some("vueCompilerOptions"), &["experimentalCompatMode"]).unwrap();
        assert!(out.contains("// compat is only for < 2.7"));
        let root = parse_object(&out).unwrap();
        let options = &root.member("vueCompilerOptions").unwrap().value;
        assert_eq!(options.member("target").unwrap().value.value, json!(2.7));
        assert!(options.member("experimentalCompatMode").is_none());
    }

    #[test]
    fn removes_last_member_without_trailing_comma() {
        let src = r#"{"vueCompilerOptions": {"target": 2.7, "experimentalCompatMode": 2}}"#;
        let out =
            remove_members(src, Some("vueCompilerOptions"), &["experimentalCompatMode"]).unwrap();
        let root = parse_object(&out).unwrap();
        let options = &root.member("vueCompilerOptions").unwrap().value;
        assert_eq!(options.member("target").unwrap().value.value, json!(2.7));
        assert!(options.member("experimentalCompatMode").is_none());
    }

    #[test]
    fn removes_only_member_leaving_empty_object() {
        let src =
            r#"{"vueCompilerOptions": {"experimentalCompatMode": 2}, "include": ["src/**/*"]}"#;
        let out =
            remove_members(src, Some("vueCompilerOptions"), &["experimentalCompatMode"]).unwrap();
        let root = parse_object(&out).unwrap();
        assert_eq!(
            root.member("vueCompilerOptions").unwrap().value.value,
            json!({})
        );
    }

    #[test]
    fn rejects_invalid_json() {
        assert!(parse_object("not json").is_err());
        assert!(parse_object("[1, 2]").is_err());
    }
}
