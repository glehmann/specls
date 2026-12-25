//! Semantic tokens: the highlighting of the grammar's `highlights.scm`, for
//! the editors that color the specs and rpm's macro files with the server.

use std::sync::LazyLock;

use lsp_types::{
    Position, SemanticToken, SemanticTokenModifier, SemanticTokenType, SemanticTokensLegend,
};
use tree_sitter::{Parser, Query, QueryCursor, StreamingIterator, Tree};

use crate::{document::Document, sysmacros};

const HIGHLIGHTS: &str = include_str!("../grammar/queries/highlights.scm");

const TYPES: &[SemanticTokenType] = &[
    SemanticTokenType::COMMENT,
    SemanticTokenType::KEYWORD,
    SemanticTokenType::OPERATOR,
    SemanticTokenType::MACRO,
    SemanticTokenType::FUNCTION,
    SemanticTokenType::PARAMETER,
    SemanticTokenType::NAMESPACE,
    SemanticTokenType::TYPE,
    SemanticTokenType::STRING,
    SemanticTokenType::NUMBER,
    SemanticTokenType::DECORATOR,
    SemanticTokenType::PROPERTY,
    SemanticTokenType::new("label"),
    SemanticTokenType::VARIABLE,
];

const MODIFIERS: &[SemanticTokenModifier] = &[
    SemanticTokenModifier::DECLARATION,
    SemanticTokenModifier::READONLY,
    SemanticTokenModifier::DEFAULT_LIBRARY,
];

/// The query, and the token of each of its captures: `None` for those
/// clearing the tokens under them, like `@none` and the punctuation, which
/// the editor's grammar colors.
static QUERY: LazyLock<(Query, Vec<Option<Token>>)> = LazyLock::new(|| {
    let query = Query::new(&crate::RPMSPEC.into(), HIGHLIGHTS).expect("the grammar's query");
    let tokens = query.capture_names().iter().map(|name| token(name)).collect();
    (query, tokens)
});

/// A token type and its modifiers, as indexes and bits of the legend.
type Token = (u32, u32);

pub fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend { token_types: TYPES.to_vec(), token_modifiers: MODIFIERS.to_vec() }
}

/// The token of a capture of `highlights.scm`, named like Neovim's.
fn token(capture: &str) -> Option<Token> {
    let (kind, modifier) = match capture {
        "comment" => (SemanticTokenType::COMMENT, None),
        "operator" | "keyword.operator" => (SemanticTokenType::OPERATOR, None),
        // The names of the macros defined.
        "keyword.macro" => (SemanticTokenType::MACRO, Some(SemanticTokenModifier::DECLARATION)),
        c if c.starts_with("keyword") => (SemanticTokenType::KEYWORD, None),
        // The builtins, like the autosetup of %autosetup. Mitos maps a
        // variable of the default library to variable.builtin, the scope
        // that its own queries give them.
        "constant.builtin" => {
            (SemanticTokenType::VARIABLE, Some(SemanticTokenModifier::DEFAULT_LIBRARY))
        }
        "function.macro" | "constant.macro" => (SemanticTokenType::MACRO, None),
        "function" => (SemanticTokenType::FUNCTION, None),
        "variable.parameter" => (SemanticTokenType::PARAMETER, None),
        "module" => (SemanticTokenType::NAMESPACE, None),
        "module.builtin" => {
            (SemanticTokenType::NAMESPACE, Some(SemanticTokenModifier::DEFAULT_LIBRARY))
        }
        "type.definition" => (SemanticTokenType::TYPE, Some(SemanticTokenModifier::DECLARATION)),
        c if c.starts_with("string") => (SemanticTokenType::STRING, None),
        c if c.starts_with("number") => (SemanticTokenType::NUMBER, None),
        c if c.starts_with("attribute") => (SemanticTokenType::DECORATOR, None),
        "property" => (SemanticTokenType::PROPERTY, None),
        "label" => (SemanticTokenType::new("label"), None),
        "constant" => (SemanticTokenType::VARIABLE, Some(SemanticTokenModifier::READONLY)),
        _ => return None,
    };
    let index = TYPES.iter().position(|t| *t == kind)? as u32;
    let bits = modifier.map_or(0, |m| 1 << MODIFIERS.iter().position(|n| *n == m).unwrap_or(0));
    Some((index, bits))
}

/// The tokens of `doc`, encoded relative to each other.
pub fn tokens(doc: &Document) -> Vec<SemanticToken> {
    encode(doc, &paint(&doc.text, &doc.tree))
}

/// The tokens of one of rpm's macro files. The grammar reads a definition,
/// `%name body`, as the expansion of `%name`, so each definition is parsed
/// as `%define name body`, like in a spec. The `%` takes the color of the
/// name.
pub fn macro_file_tokens(doc: &Document) -> Vec<SemanticToken> {
    const DEFINE: &str = "define ";
    let percents: Vec<usize> = sysmacros::definitions(&doc.text)
        .into_iter()
        .map(|(_, line)| {
            doc.offset(Position::new(line, 0)) + doc.line(line as usize).find('%').unwrap_or(0)
        })
        .collect();
    let mut text = String::with_capacity(doc.text.len() + percents.len() * DEFINE.len());
    let mut from = 0;
    for &percent in &percents {
        text.push_str(&doc.text[from..=percent]);
        text.push_str(DEFINE);
        from = percent + 1;
    }
    text.push_str(&doc.text[from..]);
    let mut parser = Parser::new();
    let Some(tree) =
        parser.set_language(&crate::RPMSPEC.into()).ok().and(parser.parse(&text, None))
    else {
        return Vec::new();
    };
    let painted = paint(&text, &tree);
    let mut shift = 0;
    let mut percents = percents.into_iter().peekable();
    let mapped: Vec<_> = (0..doc.text.len())
        .map(|i| {
            if percents.next_if_eq(&i).is_some() {
                shift += DEFINE.len();
                painted[i + shift + 1]
            } else {
                painted[i + shift]
            }
        })
        .collect();
    encode(doc, &mapped)
}

/// The token of each byte of `text`. The captures are painted in the order
/// the query gives them, each over those before, like Neovim: a later
/// pattern overrides an earlier one on the same node.
fn paint(text: &str, tree: &Tree) -> Vec<Option<Token>> {
    let (query, tokens) = &*QUERY;
    let mut painted: Vec<Option<Token>> = vec![None; text.len()];
    let mut cursor = QueryCursor::new();
    let mut captures = cursor.captures(query, tree.root_node(), text.as_bytes());
    while let Some((m, index)) = captures.next() {
        let capture = m.captures()[*index];
        if query.capture_names()[capture.index as usize].starts_with('_') {
            continue;
        }
        painted[capture.node.byte_range()].fill(tokens[capture.index as usize]);
    }
    painted
}

/// The tokens of `doc`, from the token of each byte, encoded relative to each
/// other. The tokens stop at the line ends, for the clients without multiline
/// tokens.
fn encode(doc: &Document, painted: &[Option<Token>]) -> Vec<SemanticToken> {
    let mut encoded = Vec::new();
    let (mut line, mut character) = (0, 0);
    let mut start = 0;
    while start < painted.len() {
        if doc.text.as_bytes()[start] == b'\n' {
            start += 1;
            continue;
        }
        let token = painted[start];
        let mut end = start + 1;
        while end < painted.len() && painted[end] == token && doc.text.as_bytes()[end] != b'\n' {
            end += 1;
        }
        let text = &doc.text[start..end];
        if let Some((kind, modifiers)) = token
            && !text.trim().is_empty()
            && doc.text.is_char_boundary(start)
            && doc.text.is_char_boundary(end)
        {
            let position = doc.position(start);
            let delta_line = position.line - line;
            encoded.push(SemanticToken {
                delta_line,
                delta_start: position.character - if delta_line == 0 { character } else { 0 },
                length: text.encode_utf16().count() as u32,
                token_type: kind,
                token_modifiers_bitset: modifiers,
            });
            (line, character) = (position.line, position.character);
        }
        start = end;
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::doc;

    /// The tokens of `text`, as their line, column, text and type.
    fn decoded(text: &str) -> Vec<(u32, u32, String, String)> {
        let d = doc(text);
        let (mut line, mut character) = (0, 0);
        tokens(&d)
            .into_iter()
            .map(|t| {
                line += t.delta_line;
                character =
                    if t.delta_line == 0 { character + t.delta_start } else { t.delta_start };
                let lines: Vec<&str> = text.lines().collect();
                let units: Vec<u16> = lines[line as usize].encode_utf16().collect();
                let range = character as usize..(character + t.length) as usize;
                let word = String::from_utf16(&units[range]).unwrap();
                (line, character, word, TYPES[t.token_type as usize].as_str().to_string())
            })
            .collect()
    }

    #[test]
    fn macro_files_are_highlighted_as_definitions() {
        let text = "\
# The libraries.
%_libdir\t%{_exec_prefix}/%{_lib}
%py_build(n:) %{?n:-n %{n}} \\
%setup %{-n}
";
        let d = Document::new(
            &mut crate::document::tests::parser(),
            "file:///usr/lib/rpm/macros".parse().unwrap(),
            1,
            text.into(),
        )
        .unwrap();
        let (mut line, mut character) = (0, 0);
        let tokens: Vec<_> = macro_file_tokens(&d)
            .into_iter()
            .map(|t| {
                line += t.delta_line;
                character =
                    if t.delta_line == 0 { character + t.delta_start } else { t.delta_start };
                let units: Vec<u16> = d.line(line as usize).encode_utf16().collect();
                let range = character as usize..(character + t.length) as usize;
                let word = String::from_utf16(&units[range]).unwrap();
                (line, word, TYPES[t.token_type as usize].as_str().to_string())
            })
            .collect();
        let has = |line, word: &str, kind: &str| {
            assert!(
                tokens.iter().any(|(l, w, k)| *l == line && w == word && k == kind),
                "no {kind} {word} on line {line} in {tokens:?}"
            );
        };
        has(0, "# The libraries.", "comment");
        has(1, "%_libdir", "macro");
        has(1, "_exec_prefix", "macro");
        has(2, "%py_build", "macro");
        has(2, "n", "macro");
        // The continuation of a definition is no definition.
        assert!(!tokens.iter().any(|(_, w, _)| w == "%setup"), "{tokens:?}");
        has(3, "-n", "parameter");
    }

    #[test]
    fn the_lua_code_is_left_to_the_editor() {
        let tokens = decoded(
            "\
%global next %{lua:
  print(1 + tonumber(\"%{ver}\"));
  print(2);
}
%global base %{basename:/a/b}
",
        );
        let words: Vec<(u32, &str)> = tokens.iter().map(|(l, _, w, _)| (*l, w.as_str())).collect();
        assert_eq!(
            words,
            [
                (0, "global"),
                (0, "next"),
                (0, "lua:"),
                (1, "ver"),
                (4, "global"),
                (4, "base"),
                (4, "basename:"),
                (4, "/a/b"),
            ]
        );
    }

    #[test]
    fn the_query_of_the_grammar_is_valid() {
        assert!(QUERY.1.iter().any(Option::is_some));
    }

    #[test]
    fn specs_are_highlighted_like_the_grammar_tells() {
        let tokens = decoded(
            "\
Name: foo
BuildRequires: pkgconfig(glib-2.0) >= 2
%global ver 1
# é %{ver}
%build
make %{?_smp_mflags} V=%{ver}
%prep
%autosetup -p1
",
        );
        let has = |line, word: &str, kind: &str| {
            assert!(
                tokens.iter().any(|(l, _, w, k)| *l == line && w == word && k == kind),
                "no {kind} {word} on line {line} in {tokens:?}"
            );
        };
        has(0, "Name:", "type");
        has(1, "BuildRequires:", "type");
        has(1, "glib-2.0", "parameter");
        has(1, ">=", "operator");
        has(2, "global", "keyword");
        has(2, "ver", "macro");
        has(3, "# é %{ver}", "comment");
        has(4, "%build", "namespace");
        has(5, "_smp_mflags", "macro");
        has(5, "ver", "macro");
        has(7, "autosetup", "variable");
        let library = 1
            << MODIFIERS.iter().position(|m| *m == SemanticTokenModifier::DEFAULT_LIBRARY).unwrap();
        assert_eq!(token("constant.builtin").map(|(_, bits)| bits), Some(library));
        // The shell code itself is left to the editor's grammar.
        assert!(!tokens.iter().any(|(_, _, w, _)| w.contains("make")), "{tokens:?}");
    }
}
