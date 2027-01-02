//! Go to Definition for extension-less module specifiers such as
//! `import JNPFForm from './Form'` (meaning `./Form.vue`).
//!
//! Webpack / Vue CLI resolve a relative import by trying extensions in order;
//! `vtsls` alone often resolves it to nothing or to a sibling script file. This
//! picks the file the bundler would pick — preferring `Form.vue`, never
//! `Form.css` / `Form.html` / other assets unless the import names them.

use openidea_plugin::{Location, Position, Range, text};

/// Extensions tried for an import without one, in priority order. Asset
/// extensions such as `.css`, `.scss` and `.html` are deliberately absent: a
/// bare `./Form` must not jump to a style sheet or template file.
const EXTENSIONS: &[&str] = &["vue", "ts", "tsx", "js", "jsx", "mjs", "cjs", "json"];

/// Resolves the module specifier at `at` (string literal or the import's binding)
/// to the file it names.
///
/// `project_root` is used for `@/` aliases (`@/x` → `<root>/src/x`).
/// `exists` answers whether an absolute path is an existing file in the project.
pub fn definition(
    path: &str,
    source: &str,
    at: Position,
    project_root: Option<&str>,
    exists: &dyn Fn(&str) -> bool,
) -> Vec<Location> {
    let Some(offset) = text::offset(source, at) else {
        return Vec::new();
    };
    let specs = specifiers(source);
    let found = specs
        .iter()
        .find(|s| s.content.0 <= offset && offset <= s.content.1)
        .or_else(|| {
            specs
                .iter()
                .find(|s| s.statement.0 <= offset && offset <= s.statement.1)
        });
    let Some(spec) = found else {
        return Vec::new();
    };
    let sep = if path.contains('\\') && !path.contains('/') {
        '\\'
    } else {
        '/'
    };
    let doc_dir = match path.rfind(['/', '\\']) {
        Some(i) => &path[..i],
        None => "",
    };
    let Some(base) = resolve_specifier(&spec.spec, doc_dir, project_root, sep) else {
        return Vec::new();
    };
    let candidates = candidate_paths(&base, has_extension(&spec.spec), sep);
    let Some(target) = candidates.into_iter().find(|candidate| exists(candidate)) else {
        return Vec::new();
    };
    vec![Location {
        path: target,
        range: Range::new(Position::new(0, 0), Position::new(0, 0)),
    }]
}

/// A module specifier string in the source, with its byte ranges.
struct Specifier {
    spec: String,
    /// Inside the quotes.
    content: (usize, usize),
    /// From the `import` / `export` keyword to the closing quote (or the string
    /// itself for `require()` / dynamic `import()`).
    statement: (usize, usize),
}

fn specifiers(source: &str) -> Vec<Specifier> {
    let bytes = source.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'/' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'/' {
                i = source[i..].find('\n').map_or(bytes.len(), |p| i + p + 1);
                continue;
            }
            if bytes[i + 1] == b'*' {
                i = source[i + 2..]
                    .find("*/")
                    .map_or(bytes.len(), |p| i + 2 + p + 2);
                continue;
            }
        }
        if b == b'\'' || b == b'"' || b == b'`' {
            let quote = b;
            let start = i + 1;
            let mut j = start;
            let mut escaped = false;
            while j < bytes.len() {
                let c = bytes[j];
                if escaped {
                    escaped = false;
                } else if c == b'\\' {
                    escaped = true;
                } else if c == quote {
                    break;
                }
                j += 1;
            }
            if j >= bytes.len() {
                break;
            }
            // Template literals are not module specifiers here.
            if quote != b'`' && is_specifier_context(source, i) {
                let spec = source[start..j].to_owned();
                let statement = match statement_keyword(source, i) {
                    Some(keyword) => (keyword, j + 1),
                    None => (start, j),
                };
                out.push(Specifier {
                    spec,
                    content: (start, j),
                    statement,
                });
            }
            i = j + 1;
            continue;
        }
        i += 1;
    }
    out
}

fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$'
}

fn ends_with_word(text: &str, word: &str) -> bool {
    let Some(prefix) = text.strip_suffix(word) else {
        return false;
    };
    !prefix.as_bytes().last().is_some_and(|b| is_ident_byte(*b))
}

/// Whether the quote at `quote` opens a module specifier: after `from`,
/// `import`, `require(` or `import(`.
fn is_specifier_context(source: &str, quote: usize) -> bool {
    let before = source[..quote].trim_end();
    if let Some(inner) = before.strip_suffix('(') {
        let inner = inner.trim_end();
        return ends_with_word(inner, "require") || ends_with_word(inner, "import");
    }
    ends_with_word(before, "from") || ends_with_word(before, "import")
}

/// The byte offset of the `import` / `export` keyword that owns the statement
/// containing `quote`, when there is one.
fn statement_keyword(source: &str, quote: usize) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut i = quote;
    loop {
        while i > 0 {
            let b = bytes[i - 1];
            let c = b as char;
            if c.is_whitespace() || matches!(c, '{' | '}' | ',' | '*') {
                i -= 1;
            } else {
                break;
            }
        }
        if i == 0 {
            return None;
        }
        let end = i;
        let mut start = i;
        while start > 0 && is_ident_byte(bytes[start - 1]) {
            start -= 1;
        }
        if start == end {
            // A punctuation that is not part of an import clause (e.g. `(`, `;`, `=`).
            return None;
        }
        let word = &source[start..end];
        if word == "import" || word == "export" {
            return Some(start);
        }
        i = start;
    }
}

/// Whether the specifier already names a file extension (`./Form.vue`).
fn has_extension(spec: &str) -> bool {
    let clean = spec.split(['?', '#']).next().unwrap_or(spec);
    let last = clean.rsplit(['/', '\\']).next().unwrap_or(clean);
    last.rfind('.').is_some_and(|i| i > 0 && i + 1 < last.len())
}

/// The absolute base path the specifier names, before extension resolution.
fn resolve_specifier(
    spec: &str,
    doc_dir: &str,
    project_root: Option<&str>,
    sep: char,
) -> Option<String> {
    let clean = spec.split(['?', '#']).next().unwrap_or(spec).trim();
    if clean.is_empty() {
        return None;
    }
    let base = if let Some(rest) = clean.strip_prefix("@/") {
        let root = project_root?.trim_end_matches(['/', '\\']);
        format!(
            "{root}{sep}src{sep}{}",
            rest.replace(['/', '\\'], &sep.to_string())
        )
    } else if clean == "." || clean == ".." || clean.starts_with("./") || clean.starts_with("../") {
        format!(
            "{doc_dir}{sep}{}",
            clean.replace(['/', '\\'], &sep.to_string())
        )
    } else {
        // Bare package specifier (`vue`) or an absolute path: leave it alone.
        return None;
    };
    normalize(&base, sep)
}

/// Resolves `.` and `..` segments, keeping a leading `/` or Windows drive.
fn normalize(path: &str, sep: char) -> Option<String> {
    let mut rest = path;
    let mut prefix = String::new();
    let bytes = rest.as_bytes();
    if bytes.len() >= 2 && bytes[1] == b':' && bytes[0].is_ascii_alphabetic() {
        prefix.push_str(&rest[..2]);
        rest = &rest[2..];
    }
    let rooted = rest.starts_with('/') || rest.starts_with('\\');
    let mut parts: Vec<&str> = Vec::new();
    for seg in rest.split(['/', '\\']) {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join(&sep.to_string());
    if rooted {
        Some(format!("{prefix}{sep}{joined}"))
    } else if prefix.is_empty() {
        Some(joined)
    } else {
        Some(format!("{prefix}{sep}{joined}"))
    }
}

/// Candidate files for `base`, in bundler-like priority order.
fn candidate_paths(base: &str, has_extension: bool, sep: char) -> Vec<String> {
    if has_extension {
        return vec![base.to_owned()];
    }
    let mut out = vec![base.to_owned()];
    for ext in EXTENSIONS {
        out.push(format!("{base}.{ext}"));
    }
    for ext in EXTENSIONS {
        out.push(format!("{base}{sep}index.{ext}"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `definition` against an in-memory set of existing files.
    fn jump(
        files: &[&str],
        doc: &str,
        source: &str,
        needle: &str,
        root: Option<&str>,
    ) -> Option<String> {
        let at = source
            .find(needle)
            .map(|i| text::position(source, i + needle.len() / 2))
            .expect("needle");
        let exists = |candidate: &str| files.contains(&candidate);
        let found = definition(doc, source, at, root, &exists);
        found.into_iter().next().map(|l| l.path)
    }

    #[test]
    fn extensionless_import_resolves_to_the_vue_file() {
        // Same-name js/html/css files exist too: `.vue` still wins.
        let files = [
            "/p/src/components/Form.vue",
            "/p/src/components/Form.js",
            "/p/src/components/Form.css",
            "/p/src/components/Form.html",
        ];
        let src = "import JNPFForm from './Form'\n";
        let doc = "/p/src/components/Home.vue";
        assert_eq!(
            jump(&files, doc, src, "./Form", None).as_deref(),
            Some("/p/src/components/Form.vue")
        );
        // Also from the binding name.
        assert_eq!(
            jump(&files, doc, src, "JNPFForm", None).as_deref(),
            Some("/p/src/components/Form.vue")
        );
    }

    #[test]
    fn falls_back_to_script_extensions_and_never_to_assets() {
        let doc = "/p/src/App.vue";
        let src = "import Form from './Form'\n";
        // Only a script file: jump to it.
        assert_eq!(
            jump(&["/p/src/Form.js"], doc, src, "./Form", None).as_deref(),
            Some("/p/src/Form.js")
        );
        assert_eq!(
            jump(
                &["/p/src/Form.ts", "/p/src/Form.js"],
                doc,
                src,
                "./Form",
                None
            )
            .as_deref(),
            Some("/p/src/Form.ts")
        );
        // Only assets: no jump.
        assert_eq!(
            jump(
                &["/p/src/Form.css", "/p/src/Form.html", "/p/src/Form.scss"],
                doc,
                src,
                "./Form",
                None
            ),
            None
        );
    }

    #[test]
    fn explicit_extension_and_directory_index() {
        let doc = "/p/src/App.vue";
        assert_eq!(
            jump(
                &["/p/src/Form.css", "/p/src/Form.vue"],
                doc,
                "import './Form.css'\n",
                "./Form.css",
                None
            )
            .as_deref(),
            Some("/p/src/Form.css")
        );
        // A directory `Form/index.vue` is used when no `Form.*` file exists.
        assert_eq!(
            jump(
                &["/p/src/Form/index.vue"],
                doc,
                "import Form from './Form'\n",
                "./Form",
                None
            )
            .as_deref(),
            Some("/p/src/Form/index.vue")
        );
        // Webpack precedence: a `Form.js` file wins over `Form/index.vue`.
        assert_eq!(
            jump(
                &["/p/src/Form/index.vue", "/p/src/Form.js"],
                doc,
                "import Form from './Form'\n",
                "./Form",
                None
            )
            .as_deref(),
            Some("/p/src/Form.js")
        );
        // A query string on the specifier is ignored.
        assert_eq!(
            jump(
                &["/p/src/Form.vue"],
                doc,
                "import Form from './Form.vue?type=script'\n",
                "./Form.vue?type=script",
                None
            )
            .as_deref(),
            Some("/p/src/Form.vue")
        );
    }

    #[test]
    fn relative_parent_and_at_alias() {
        let files = ["/p/src/components/Form.vue", "/p/src/utils.js"];
        assert_eq!(
            jump(
                &files,
                "/p/src/views/Home.vue",
                "import Form from '../components/Form'\n",
                "../components/Form",
                Some("/p")
            )
            .as_deref(),
            Some("/p/src/components/Form.vue")
        );
        assert_eq!(
            jump(
                &files,
                "/p/src/views/Home.vue",
                "import Form from '@/components/Form'\n",
                "@/components/Form",
                Some("/p")
            )
            .as_deref(),
            Some("/p/src/components/Form.vue")
        );
        // Without the project root the alias cannot be resolved.
        assert_eq!(
            jump(
                &files,
                "/p/src/views/Home.vue",
                "import Form from '@/components/Form'\n",
                "@/components/Form",
                None
            ),
            None
        );
    }

    #[test]
    fn require_dynamic_import_and_export_from() {
        let files = ["/p/src/Form.vue", "/p/src/util.js", "/p/src/a.js"];
        let doc = "/p/src/App.js";
        assert_eq!(
            jump(
                &files,
                doc,
                "const Form = require('./Form')\n",
                "./Form",
                None
            )
            .as_deref(),
            Some("/p/src/Form.vue")
        );
        assert_eq!(
            jump(&files, doc, "const m = import('./Form')\n", "./Form", None).as_deref(),
            Some("/p/src/Form.vue")
        );
        assert_eq!(
            jump(&files, doc, "export * from './util'\n", "./util", None).as_deref(),
            Some("/p/src/util.js")
        );
        assert_eq!(
            jump(&files, doc, "export { x } from './a'\n", "./a", None).as_deref(),
            Some("/p/src/a.js")
        );
    }

    #[test]
    fn ignores_non_specifier_strings_and_packages() {
        let files = ["/p/src/Form.vue"];
        let doc = "/p/src/App.js";
        // A plain string in code is not an import.
        assert_eq!(
            jump(&files, doc, "const s = './Form'\n", "./Form", None),
            None
        );
        // A package name is left to the language server.
        assert_eq!(
            jump(&files, doc, "import Vue from 'vue'\n", "'vue'", None),
            None
        );
        // A commented-out import is ignored.
        assert_eq!(
            jump(&files, doc, "// import X from './Form'\n", "./Form", None),
            None
        );
    }

    #[test]
    fn normalizes_windows_separators() {
        let files = ["C:\\p\\src\\Form.vue"];
        let doc = "C:\\p\\src\\views\\Home.vue";
        let src = "import Form from '../Form'\n";
        let at = text::position(src, src.find("../Form").unwrap() + 3);
        let exists = |candidate: &str| files.contains(&candidate);
        let found = definition(doc, src, at, Some("C:\\p"), &exists);
        assert_eq!(
            found.into_iter().next().map(|l| l.path).as_deref(),
            Some("C:\\p\\src\\Form.vue")
        );
    }
}
