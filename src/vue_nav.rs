//! Fallback Go to Definition inside a Vue single-file component.
//!
//! `vtsls` + `vue-language-server` resolve template members only when the project's
//! type setup is right; this covers the common case where a template expression
//! (`@click="showPicture"`, `{{ showPicture(item) }}`, `:prop="…"`, `v-if="…"`)
//! must jump to the matching member in the `<script>` options
//! (`methods`, `computed`, `watch`, `data`, `props`, `setup`) or to a
//! `<script setup>` top-level declaration, even when that inference is unavailable.

use openidea_plugin::{Location, Position, Range, text};

/// Resolves the identifier at `at` in `path` to its declaration(s) in the same SFC.
pub fn definition(path: &str, source: &str, at: Position) -> Vec<Location> {
    if !path.to_ascii_lowercase().ends_with(".vue") {
        return Vec::new();
    }
    let Some(at_byte) = text::offset(source, at) else {
        return Vec::new();
    };
    let Some(template) = block(source, "template") else {
        return Vec::new();
    };
    if at_byte < template.start || at_byte > template.end {
        return Vec::new();
    }
    let Some((start, end)) = word_at(source, at_byte) else {
        return Vec::new();
    };
    let ident = &source[start..end];
    if !is_identifier(ident) {
        return Vec::new();
    }
    if !inside_expression(
        &source[template.start..template.end],
        start - template.start,
    ) {
        return Vec::new();
    }
    let Some(script) = block(source, "script") else {
        return Vec::new();
    };
    let script_text = &source[script.start..script.end];
    let spans = find_declarations(script_text, ident);
    if spans.is_empty() {
        return Vec::new();
    }
    spans
        .into_iter()
        .map(|(name_start, name_end)| Location {
            path: path.to_owned(),
            range: Range::new(
                text::position(source, script.start + name_start),
                text::position(source, script.start + name_end),
            ),
        })
        .collect()
}

/// Content range of an SFC block (`<template>`, `<script>`), excluding its tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Block {
    start: usize,
    end: usize,
}

fn block(source: &str, tag: &str) -> Option<Block> {
    let open = format!("<{tag}");
    let close = format!("</{tag}");
    let mut search = 0;
    loop {
        let rel = source[search..].find(&open)?;
        let at = search + rel;
        if !matches!(after_tag(&source[at + open.len()..]), Some(c) if c.is_whitespace() || c == '>')
        {
            search = at + open.len();
            continue;
        }
        let content_start = source[at..].find('>').map(|i| at + i + 1)?;
        // Nested `<template v-if>` blocks are allowed, so match by depth.
        let mut depth = 1usize;
        let mut pos = content_start;
        loop {
            let next_open = find_open(&source[pos..], &open).map(|i| pos + i);
            let next_close = source[pos..].find(&close).map(|i| pos + i);
            match (next_open, next_close) {
                (Some(o), Some(c)) if o < c => {
                    depth += 1;
                    pos = o + open.len();
                }
                (_, Some(c)) => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(Block {
                            start: content_start,
                            end: c,
                        });
                    }
                    pos = c + close.len();
                }
                _ => return None,
            }
        }
    }
}

fn find_open(text: &str, open: &str) -> Option<usize> {
    let mut search = 0;
    while search < text.len() {
        let at = search + text[search..].find(open)?;
        if matches!(after_tag(&text[at + open.len()..]), Some(c) if c.is_whitespace() || c == '>') {
            return Some(at);
        }
        search = at + open.len();
    }
    None
}

fn after_tag(text: &str) -> Option<char> {
    text.chars().next()
}

/// The identifier around the byte offset `at` (the cursor may be on either edge).
fn word_at(source: &str, at: usize) -> Option<(usize, usize)> {
    let bytes = source.as_bytes();
    if at > bytes.len() {
        return None;
    }
    let mut start = at;
    while start > 0 && is_word_byte(bytes[start - 1]) {
        start -= 1;
    }
    let mut end = at;
    while end < bytes.len() && is_word_byte(bytes[end]) {
        end += 1;
    }
    (start < end).then_some((start, end))
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b == b'$'
}

fn is_identifier(word: &str) -> bool {
    let mut chars = word.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

/// Whether the offset `at` inside [`template`] is a Vue expression position:
/// a `{{ … }}` interpolation or a bound attribute value (`@click`, `:prop`, `v-*`).
fn inside_expression(template: &str, at: usize) -> bool {
    if at <= template.len()
        && let Some(open) = template[..at].rfind("{{")
        && !template[open + 2..at].contains("}}")
        && template[at..].contains("}}")
    {
        return true;
    }
    attribute_name(template, at).is_some_and(|name| is_binding(&name))
}

fn is_binding(name: &str) -> bool {
    name.starts_with('@') || name.starts_with(':') || name.starts_with("v-")
}

/// The attribute whose quoted value contains `at`, if any.
fn attribute_name(template: &str, at: usize) -> Option<String> {
    let before = &template[..at];
    let bytes = before.as_bytes();
    let mut best: Option<(usize, usize)> = None; // (name_end, value_start)
    for (pattern, quote) in [("=\"", b'"'), ("='", b'\'')] {
        if let Some(p) = before.rfind(pattern) {
            let value_start = p + 2;
            if !bytes[value_start..].contains(&quote)
                && best.is_none_or(|(_, start)| value_start > start)
            {
                best = Some((p, value_start));
            }
        }
    }
    let (name_end, _) = best?;
    let head = before[..name_end].trim_end();
    let name: String = head
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '@' | '.' | '#'))
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    (!name.is_empty()).then_some(name)
}

/// Finds where `name` is declared inside the SFC's script text.
fn find_declarations(script: &str, name: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for section in ["methods", "computed", "watch"] {
        if let Some(range) = object_section(script, section) {
            out.extend(members_in(script, range, name));
        }
    }
    for keyword in ["data", "setup"] {
        if let Some(range) = returned_object(script, keyword) {
            out.extend(members_in(script, range, name));
        }
    }
    if let Some(span) = props_member(script, name) {
        out.push(span);
    }
    out.sort();
    out.dedup();
    if out.is_empty() {
        // `<script setup>` and other top-level declarations.
        out = top_level_declarations(script, name);
    }
    out
}

fn skip_ws(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// Finds `word` as a whole identifier at or after `from`.
fn find_word(script: &str, word: &str, from: usize) -> Option<usize> {
    let bytes = script.as_bytes();
    let mut search = from;
    while search < bytes.len() {
        let rel = script[search..].find(word)?;
        let at = search + rel;
        let before_ok = at == 0 || !is_word_byte(bytes[at - 1]);
        let after = at + word.len();
        let after_ok = after >= bytes.len() || !is_word_byte(bytes[after]);
        if before_ok && after_ok {
            return Some(at);
        }
        search = at + word.len();
    }
    None
}

/// Content range of `key: { … }` inside the script text.
fn object_section(script: &str, key: &str) -> Option<(usize, usize)> {
    let bytes = script.as_bytes();
    let mut search = 0;
    while let Some(pos) = find_word(script, key, search) {
        let mut i = skip_ws(bytes, pos + key.len());
        if bytes.get(i) == Some(&b':') {
            i = skip_ws(bytes, i + 1);
            if bytes.get(i) == Some(&b'{') {
                let end = matching_delimiter(script, i)?;
                return Some((i + 1, end));
            }
        }
        search = pos + key.len();
    }
    None
}

/// Byte offset of the matching `}`/`]`/`)` for the opener at `open`.
fn matching_delimiter(script: &str, open: usize) -> Option<usize> {
    let bytes = script.as_bytes();
    let (open_byte, close_byte) = match bytes.get(open)? {
        b'{' => (b'{', b'}'),
        b'[' => (b'[', b']'),
        b'(' => (b'(', b')'),
        _ => return None,
    };
    let mut depth = 0usize;
    let mut i = open;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
        } else if is_comment_start(script, i) {
            i = skip_comment(script, i);
            continue;
        } else {
            match b {
                b'"' | b'\'' | b'`' => quote = Some(b),
                b if b == open_byte => depth += 1,
                b if b == close_byte => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(i);
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

fn is_comment_start(script: &str, i: usize) -> bool {
    let rest = &script[i..];
    rest.starts_with("//") || rest.starts_with("/*")
}

fn skip_comment(script: &str, i: usize) -> usize {
    let rest = &script[i..];
    if rest.starts_with("//") {
        return script[i..].find('\n').map_or(script.len(), |j| i + j + 1);
    }
    rest.find("*/").map_or(script.len(), |j| i + j + 2)
}

fn skip_string(script: &str, i: usize) -> usize {
    let bytes = script.as_bytes();
    let quote = bytes[i];
    let mut j = i + 1;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j += 2;
            continue;
        }
        if bytes[j] == quote {
            return j + 1;
        }
        j += 1;
    }
    bytes.len()
}

/// The members declared at the top level of an object body `range` whose key is
/// `name` (`name() {}`, `async name() {}`, `name: …`, `'name': …`, `name` shorthand).
fn members_in(script: &str, range: (usize, usize), name: &str) -> Vec<(usize, usize)> {
    let bytes = script.as_bytes();
    let (start, end) = range;
    let end = end.min(bytes.len());
    let mut out = Vec::new();
    let mut i = start;
    let mut depth = 0i32;
    let mut expect_key = true;
    while i < end {
        let b = bytes[i];
        if is_comment_start(script, i) {
            i = skip_comment(script, i);
            continue;
        }
        if b == b'"' || b == b'\'' || b == b'`' {
            if depth == 0 && expect_key {
                let key_start = i + 1;
                let key_end = skip_string(script, i);
                let inner_end = key_end.saturating_sub(1).max(key_start);
                let key = &script[key_start..inner_end];
                let after = skip_ws(bytes, key_end);
                let is_member = matches!(
                    bytes.get(after),
                    Some(b'(') | Some(b':') | Some(b',') | Some(b'}')
                );
                if is_member && key == name {
                    out.push((key_start, inner_end));
                }
                expect_key = false;
                i = key_end;
                continue;
            }
            i = skip_string(script, i);
            continue;
        }
        match b {
            b'(' | b'[' | b'{' => {
                depth += 1;
                i += 1;
                continue;
            }
            b')' | b']' => {
                depth -= 1;
                i += 1;
                continue;
            }
            b'}' => {
                if depth == 0 {
                    break;
                }
                depth -= 1;
                i += 1;
                continue;
            }
            _ => {}
        }
        if depth > 0 {
            i += 1;
            continue;
        }
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b',' {
            expect_key = true;
            i += 1;
            continue;
        }
        if b == b'*' {
            // generator method: `*name() {}`
            i += 1;
            continue;
        }
        if expect_key && is_ident_start(b) {
            let key_start = i;
            let mut j = i;
            while j < end && is_word_byte(bytes[j]) {
                j += 1;
            }
            let key = &script[key_start..j];
            let after = skip_ws(bytes, j);
            let is_member = matches!(
                bytes.get(after),
                Some(b'(') | Some(b':') | Some(b',') | Some(b'}')
            );
            // `async name()`, `get name()`, `set name()` prefix the real key.
            if !is_member && matches!(key, "async" | "get" | "set") {
                i = j;
                continue;
            }
            if is_member && key == name {
                out.push((key_start, j));
            }
            expect_key = false;
            i = j;
            continue;
        }
        expect_key = false;
        i += 1;
    }
    out
}

/// The object a `data()` / `setup()` returns: `return { … }` or `() => ({ … })`.
fn returned_object(script: &str, keyword: &str) -> Option<(usize, usize)> {
    let bytes = script.as_bytes();
    let mut search = 0;
    while let Some(pos) = find_word(script, keyword, search) {
        let mut i = skip_ws(bytes, pos + keyword.len());
        if bytes.get(i) == Some(&b':') {
            i = skip_ws(bytes, i + 1);
        }
        if script[i..].starts_with("function") {
            i = skip_ws(bytes, i + "function".len());
        }
        if bytes.get(i) == Some(&b'(') {
            let close = matching_delimiter(script, i)?;
            i = skip_ws(bytes, close + 1);
            if bytes.get(i) == Some(&b':') {
                // TypeScript return annotation.
                while i < bytes.len() && !matches!(bytes[i], b'{' | b'=') {
                    i += 1;
                }
            }
            let arrow = script[i..].starts_with("=>");
            if arrow {
                i = skip_ws(bytes, i + 2);
            }
            // `data: () => ({ … })`: the parenthesised object is the result.
            if arrow && bytes.get(i) == Some(&b'(') {
                let inner = skip_ws(bytes, i + 1);
                if bytes.get(inner) == Some(&b'{') {
                    let end = matching_delimiter(script, inner)?;
                    return Some((inner + 1, end));
                }
            }
            if bytes.get(i) == Some(&b'{') {
                let body_end = matching_delimiter(script, i)?;
                if let Some(ret) = find_word(script, "return", i + 1)
                    && ret < body_end
                {
                    let mut j = skip_ws(bytes, ret + "return".len());
                    if bytes.get(j) == Some(&b'(') {
                        j = skip_ws(bytes, j + 1);
                    }
                    if bytes.get(j) == Some(&b'{') {
                        let obj_end = matching_delimiter(script, j)?;
                        return Some((j + 1, obj_end));
                    }
                }
            }
        }
        search = pos + keyword.len();
    }
    None
}

/// `props: { name: … }` or `props: ['name']`.
fn props_member(script: &str, name: &str) -> Option<(usize, usize)> {
    if let Some(range) = object_section(script, "props")
        && let Some(span) = members_in(script, range, name).into_iter().next()
    {
        return Some(span);
    }
    let bytes = script.as_bytes();
    let mut search = 0;
    while let Some(pos) = find_word(script, "props", search) {
        let mut i = skip_ws(bytes, pos + 5);
        if bytes.get(i) == Some(&b':') {
            i = skip_ws(bytes, i + 1);
            if bytes.get(i) == Some(&b'[') {
                let end = matching_delimiter(script, i)?;
                let body = &script[i + 1..end];
                for quote in ['\'', '"'] {
                    let needle = format!("{quote}{name}{quote}");
                    if let Some(rel) = body.find(&needle) {
                        let at = i + 1 + rel + 1;
                        return Some((at, at + name.len()));
                    }
                }
            }
        }
        search = pos + 5;
    }
    None
}

/// `<script setup>` / top-level `function name`, `const name = …`.
fn top_level_declarations(script: &str, name: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for keyword in ["function", "const", "let", "var", "class"] {
        let mut search = 0;
        while let Some(pos) = find_word(script, keyword, search) {
            let mut i = skip_ws(script.as_bytes(), pos + keyword.len());
            if keyword == "function" && script[i..].starts_with('*') {
                i = skip_ws(script.as_bytes(), i + 1);
            }
            if script[i..].starts_with(name) {
                let after = i + name.len();
                let boundary = script
                    .as_bytes()
                    .get(after)
                    .is_none_or(|b| !is_word_byte(*b));
                if boundary {
                    out.push((i, after));
                }
            }
            search = pos + keyword.len();
        }
    }
    out.sort();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SFC: &str = r#"<template>
  <button @click="showPicture">Show</button>
  <button @click.stop="showPicture($event)">Again</button>
  <input v-on:input="showPicture" @keyup.enter="showPicture" />
  <div :title="showPicture" v-if="visible">{{ showPicture }}</div>
  <li v-for="item in items" :key="item.id" @click="showPicture(item)">{{ item.label }}</li>
  <p>showPicture is plain text</p>
  <template v-if="visible"><span>nested</span></template>
</template>

<script>
export default {
  data() {
    return { visible: true, items: [] };
  },
  props: ['label'],
  methods: {
    showPicture(item) {
      this.visible = true;
    },
    async other() {},
  },
  computed: {
    computedName() {
      return 1;
    },
  },
  watch: {
    visible() {},
  },
};
</script>
"#;

    /// Cursor inside the `sub` part of the first `needle` occurrence.
    fn cursor(source: &str, needle: &str, sub: &str) -> Position {
        let at = source.find(needle).expect("needle") + needle.find(sub).expect("sub");
        text::position(source, at + sub.len() / 2)
    }

    fn line_text(source: &str, line: u32) -> &str {
        source.lines().nth(line as usize).unwrap_or("").trim()
    }

    #[test]
    fn jumps_from_every_template_expression_form_to_the_method() {
        for needle in [
            r#"@click="showPicture""#,
            r#"@click.stop="showPicture($event)""#,
            r#"v-on:input="showPicture""#,
            r#"@keyup.enter="showPicture""#,
            r#":title="showPicture""#,
            "{{ showPicture }}",
            r#"@click="showPicture(item)""#,
        ] {
            let at = cursor(SFC, needle, "showPicture");
            let hit = definition("/p/src/App.vue", SFC, at);
            assert_eq!(hit.len(), 1, "{needle}: {hit:?}");
            assert_eq!(hit[0].path, "/p/src/App.vue");
            assert_eq!(
                line_text(SFC, hit[0].range.start.line),
                "showPicture(item) {",
                "{needle}"
            );
        }
    }

    #[test]
    fn jumps_to_data_computed_props_and_watch_members() {
        // `visible` is declared in data and also watched: both are reported.
        let at = cursor(SFC, r#"v-if="visible""#, "visible");
        let hit = definition("/p/App.vue", SFC, at);
        assert!(!hit.is_empty(), "{hit:?}");
        assert!(
            hit.iter()
                .any(|h| line_text(SFC, h.range.start.line).contains("return { visible: true")),
            "{hit:?}"
        );

        // `items` in `v-for` is a data property.
        let at = cursor(SFC, r#"v-for="item in items""#, "items");
        let hit = definition("/p/App.vue", SFC, at);
        assert_eq!(hit.len(), 1, "{hit:?}");

        // `item` is a v-for scope variable, not a script member.
        let at = cursor(SFC, "{{ item.label }}", "item");
        assert!(definition("/p/App.vue", SFC, at).is_empty());

        let text = "<template><b>{{ computedName }}</b></template>\n<script>export default { computed: { computedName() { return 1; } } };</script>";
        let at = cursor(text, "{{ computedName }}", "computedName");
        let hit = definition("/p/App.vue", text, at);
        assert_eq!(hit.len(), 1, "{hit:?}");

        let text = "<template><b>{{ label }}</b></template>\n<script>export default { props: ['label'] };</script>";
        let at = cursor(text, "{{ label }}", "label");
        assert_eq!(definition("/p/App.vue", text, at).len(), 1);
    }

    #[test]
    fn handles_method_definition_shapes() {
        for script in [
            "export default { methods: { showPicture() { return 1; } } };",
            "export default { methods: { showPicture: function () { return 1; } } };",
            "export default { methods: { showPicture: () => 1 } };",
            "export default { methods: { async showPicture() {} } };",
            "export default { methods: { 'showPicture'() {} } };",
            "export default { methods: { \"showPicture\": function () {} } };",
            "export default { methods: { showPicture, other } };",
        ] {
            let text = format!(
                "<template><button @click=\"showPicture\">x</button></template>\n<script>\n{script}\n</script>"
            );
            let at = cursor(&text, r#"@click="showPicture""#, "showPicture");
            let hit = definition("/p/App.vue", &text, at);
            assert_eq!(hit.len(), 1, "{script}: {hit:?}");
            assert!(hit[0].range.start.line >= 2, "{script}");
        }
    }

    #[test]
    fn handles_data_and_setup_shapes() {
        for script in [
            "export default { data() { return { visible: true }; } };",
            "export default { data: function () { return { visible: true }; } };",
            "export default { data: () => ({ visible: true }) };",
            "export default { setup() { return { visible: true }; } };",
        ] {
            let text = format!(
                "<template><p v-if=\"visible\">x</p></template>\n<script>\n{script}\n</script>"
            );
            let at = cursor(&text, r#"v-if="visible""#, "visible");
            let hit = definition("/p/App.vue", &text, at);
            assert_eq!(hit.len(), 1, "{script}: {hit:?}");
        }
    }

    #[test]
    fn jumps_to_a_script_setup_declaration() {
        let text = "<template><button @click=\"showPicture\">x</button></template>\n<script setup>\nfunction showPicture() {}\n</script>";
        let at = cursor(text, r#"@click="showPicture""#, "showPicture");
        let hit = definition("/p/App.vue", text, at);
        assert_eq!(hit.len(), 1, "{hit:?}");
        assert_eq!(
            line_text(text, hit[0].range.start.line),
            "function showPicture() {}"
        );

        let text = "<template><button @click=\"showPicture\">x</button></template>\n<script setup>\nconst showPicture = () => {};\n</script>";
        let at = cursor(text, r#"@click="showPicture""#, "showPicture");
        assert_eq!(definition("/p/App.vue", text, at).len(), 1);
    }

    #[test]
    fn ignores_matches_nested_in_other_functions_and_non_expressions() {
        // The call inside `other()` is not the declaration of showPicture.
        let text = "<template><button @click=\"showPicture\">x</button></template>\n<script>export default { methods: { other() { showPicture(); }, showPicture() {} } };</script>";
        let at = cursor(text, r#"@click="showPicture""#, "showPicture");
        let hit = definition("/p/App.vue", text, at);
        assert_eq!(hit.len(), 1, "{hit:?}");
        assert!(
            line_text(text, hit[0].range.start.line).contains("showPicture() {}"),
            "{}",
            line_text(text, hit[0].range.start.line)
        );

        // Cursor on a tag name, inside the script, or in plain text.
        let at = cursor(SFC, "<button", "button");
        assert!(definition("/p/App.vue", SFC, at).is_empty());

        let at = cursor(SFC, "<p>showPicture is plain text</p>", "showPicture");
        assert!(definition("/p/App.vue", SFC, at).is_empty());

        let at = cursor(SFC, "showPicture(item) {", "showPicture");
        assert!(definition("/p/App.vue", SFC, at).is_empty());

        let at = cursor(SFC, r#"@click="showPicture""#, "showPicture");
        assert!(definition("/p/App.js", SFC, at).is_empty());
    }

    #[test]
    fn unresolved_template_identifiers_return_nothing() {
        let missing = SFC.replace("showPicture(item) {", "renamed(item) {");
        let at = cursor(SFC, r#"@click="showPicture""#, "showPicture");
        assert!(definition("/p/App.vue", &missing, at).is_empty());
    }
}
