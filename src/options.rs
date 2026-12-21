//! The options of the parametric macros, like the `-p1` of `%autosetup -p1`:
//! completed after a `-`, and shown as the signature of the call typed.

use lsp_types::{
    CompletionItem, CompletionItemKind, CompletionTextEdit, Documentation, MarkupContent,
    MarkupKind, ParameterInformation, ParameterLabel, Position, SignatureHelp,
    SignatureInformation, TextEdit,
};

use crate::document::Document;
use crate::hover::Manual;

/// The options of `%setup` and `%patch`, which rpm parses itself, as getopt
/// writes them: a letter followed by `:` takes an argument.
const SETUP: &str = "a:b:cCDn:Tq";
const PATCH: &str = "b:d:EF:p:Ro:z:ZP:";

/// An option of a parametric macro.
#[derive(Debug, PartialEq)]
pub struct Opt {
    pub letter: char,
    /// The name of its argument, like `N`, when it takes one.
    pub argument: Option<String>,
    pub description: Option<String>,
}

impl Opt {
    fn label(&self) -> String {
        match &self.argument {
            Some(argument) => format!("-{} {argument}", self.letter),
            None => format!("-{}", self.letter),
        }
    }
}

/// The call of a parametric macro being typed: its name, and its arguments
/// before the cursor.
pub struct Call {
    pub name: String,
    arguments: String,
    /// The byte offset where the word under the cursor starts.
    word_start: usize,
}

/// The call of a macro at `position`, on its line: `%name args` or
/// `%{name args}`, with the cursor in its arguments.
pub fn call_at(doc: &Document, position: Position) -> Option<Call> {
    let line_start = doc.offset(Position::new(position.line, 0));
    let before = &doc.text[line_start..doc.offset(position)];
    if before.trim_start().starts_with('#') {
        return None;
    }
    let word_start = line_start + before.rfind(char::is_whitespace).map_or(0, |i| i + 1);
    // The last macro before the cursor whose arguments the cursor is in.
    let mut from = before.len();
    while let Some(percent) = before[..from].rfind('%') {
        from = percent;
        if before[..percent].ends_with('%') {
            from -= 1;
            continue;
        }
        let rest = &before[percent + 1..];
        let (braced, rest) = match rest.strip_prefix('{') {
            Some(rest) => (true, rest),
            None => (false, rest),
        };
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))?;
        let (name, arguments) = rest.split_at(end);
        if name.is_empty()
            || !arguments.starts_with([' ', '\t'])
            || braced && arguments.contains('}')
        {
            continue;
        }
        return Some(Call { name: name.into(), arguments: arguments.into(), word_start });
    }
    None
}

/// The options of the getopt string `spec`, like `a:b:cn:`, with the names
/// and descriptions of `documented`, when it has them.
pub fn parse(spec: &str, documented: &[Opt]) -> Vec<Opt> {
    let mut opts: Vec<Opt> = Vec::new();
    for c in spec.chars() {
        if c == ':' {
            opts.last_mut().map(|last| last.argument.get_or_insert_with(|| "ARG".into()));
        } else if c.is_ascii_alphanumeric() {
            opts.push(Opt { letter: c, argument: None, description: None });
        }
    }
    for opt in &mut opts {
        let Some(doc) = documented.iter().find(|d| d.letter == opt.letter) else { continue };
        opt.description = doc.description.clone();
        if opt.argument.is_some() && doc.argument.is_some() {
            opt.argument = doc.argument.clone();
        }
    }
    opts
}

/// The getopt string of the macro `name` in one of its definitions, like
/// `a:b:` in `%define name(a:b:) …` or `%name(a:b:) …`.
pub fn definition_spec(name: &str, definitions: &[String]) -> Option<String> {
    definitions.iter().find_map(|text| {
        let rest = &text[text.find(&format!("{name}("))? + name.len() + 1..];
        Some(rest[..rest.find(')')?].to_string())
    })
}

/// The getopt string of the macros rpm parses itself.
pub fn builtin_spec(name: &str) -> Option<&'static str> {
    match name {
        "setup" => Some(SETUP),
        "patch" => Some(PATCH),
        _ => None,
    }
}

/// The options the manual documents for `name`: those of `%setup` and
/// `%patch`, in the tables of their sections, and those of `%setup` and
/// `%patch` for `%autosetup`, which takes them.
pub fn documented(manual: Option<&Manual>, name: &str) -> Vec<Opt> {
    let keys: &[&str] = match name {
        "setup" => &["%setup"],
        "patch" => &["%patch"],
        "autosetup" => &["%setup", "%patch"],
        _ => &[],
    };
    keys.iter().filter_map(|key| manual?.get(key)).flat_map(table).collect()
}

/// The options of a table of the manual, its lines like `-n DIR      set the
/// name…`, and those continuing their description, further indented.
fn table(text: &str) -> Vec<Opt> {
    let mut opts: Vec<Opt> = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.strip_prefix('-') else {
            match opts.last_mut() {
                Some(Opt { description: Some(d), .. }) if line.starts_with("    ") => {
                    d.push(' ');
                    d.push_str(line.trim());
                }
                _ => {}
            }
            continue;
        };
        let mut chars = rest.chars();
        let Some(letter) = chars.next().filter(char::is_ascii_alphabetic) else { continue };
        let rest = chars.as_str();
        let Some(gap) = rest.find("  ") else { continue };
        let argument = Some(rest[..gap].trim()).filter(|a| !a.is_empty()).map(str::to_string);
        let description = Some(rest[gap..].trim().to_string());
        opts.push(Opt { letter, argument, description });
    }
    opts
}

/// The options of `call` to complete: those of the word under the cursor, if
/// it is empty or starts with `-`, but the options without argument given
/// already.
pub fn completions(
    doc: &Document,
    position: Position,
    call: &Call,
    opts: &[Opt],
) -> Vec<CompletionItem> {
    let word = &doc.text[call.word_start..doc.offset(position)];
    if !word.is_empty() && !word.starts_with('-') {
        return Vec::new();
    }
    let given: Vec<&str> = call.arguments.split_whitespace().collect();
    let range = doc.range(call.word_start..doc.offset(position));
    opts.iter()
        .enumerate()
        .filter(|(_, o)| {
            o.argument.is_some() || !given.contains(&format!("-{}", o.letter).as_str())
        })
        .map(|(i, opt)| CompletionItem {
            label: format!("-{}", opt.letter),
            kind: Some(CompletionItemKind::PROPERTY),
            detail: Some(opt.label()),
            documentation: opt.description.clone().map(Documentation::String),
            sort_text: Some(format!("{i:03}")),
            filter_text: Some(format!("-{}", opt.letter)),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit::new(
                range,
                format!("-{}", opt.letter),
            ))),
            ..Default::default()
        })
        .collect()
}

/// The signature of `call`, like `%autosetup [-a N] [-c] …`, with the option
/// typed, or whose argument is, active.
pub fn signature(call: &Call, opts: &[Opt]) -> SignatureHelp {
    let mut label = format!("%{}", call.name);
    let mut parameters = Vec::new();
    for opt in opts {
        label.push(' ');
        let start = label.encode_utf16().count() as u32;
        label.push_str(&format!("[{}]", opt.label()));
        parameters.push(ParameterInformation {
            label: ParameterLabel::LabelOffsets([start, label.encode_utf16().count() as u32]),
            documentation: opt.description.clone().map(Documentation::String),
        });
    }
    let words: Vec<&str> = call.arguments.split_whitespace().collect();
    let typing = call.arguments.ends_with(|c: char| !c.is_whitespace());
    // The option of the word typed, or of the argument typed after it.
    let current = match (typing, words.as_slice()) {
        (true, [.., option, _]) | (false, [.., option]) if is_with_argument(option, opts) => {
            Some(*option)
        }
        (true, [.., word]) => Some(*word),
        _ => None,
    };
    let active = current
        .and_then(|w| w.strip_prefix('-')?.chars().next())
        .and_then(|letter| opts.iter().position(|o| o.letter == letter));
    SignatureHelp {
        signatures: vec![SignatureInformation {
            label,
            documentation: Some(Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value: format!("The options of `%{}`.", call.name),
            })),
            parameters: Some(parameters),
            active_parameter: active.map(|i| i as u32),
        }],
        active_signature: Some(0),
        active_parameter: active.map(|i| i as u32),
    }
}

/// Whether `word` is an option taking an argument, alone, like `-n`.
fn is_with_argument(word: &str, opts: &[Opt]) -> bool {
    let mut chars = word.chars();
    let (Some('-'), Some(letter), None) = (chars.next(), chars.next(), chars.next()) else {
        return false;
    };
    opts.iter().any(|o| o.letter == letter && o.argument.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::doc;

    const MANUAL: &str = "\
#### %setup

```
-a N        unpack source N after changing to the build directory
-b N        unpack source N before changing to the build directory
-c          create the build directory (and change to it) before unpacking
-C          Create the build directory and ensure the archive contents
            are unpacked there
-n DIR      set the name of build directory
```

#### %patch

```
-b SUF      backup patched files with suffix SUF
-p N        strip N leading slashes from paths
```
";

    #[test]
    fn calls_are_found_with_their_arguments() {
        let d = doc("%prep\n%autosetup -p1 -\nmake %{foo -n x} %{bar}\n# %autosetup -\n");
        let call = |line, character| call_at(&d, Position::new(line, character));
        let at = call(1, 16).unwrap();
        assert_eq!((at.name.as_str(), at.arguments.as_str()), ("autosetup", " -p1 -"));
        assert_eq!(call(2, 13).unwrap().name, "foo");
        // Out of the braces, and before the arguments.
        assert!(call(2, 22).is_none());
        assert!(call(1, 5).is_none());
        assert!(call(3, 14).is_none());
    }

    #[test]
    fn options_take_the_names_and_descriptions_of_the_manual() {
        let manual = Manual::parse(MANUAL);
        let opts = parse("a:b:cCn:Tvp:", &documented(Some(&manual), "autosetup"));
        let labels: Vec<String> = opts.iter().map(Opt::label).collect();
        assert_eq!(labels, ["-a N", "-b N", "-c", "-C", "-n DIR", "-T", "-v", "-p N"]);
        assert_eq!(
            opts[3].description.as_deref(),
            Some("Create the build directory and ensure the archive contents are unpacked there")
        );
        // -b is the one of %setup, documented first, rather than of %patch.
        assert_eq!(
            opts[1].description.as_deref(),
            Some("unpack source N before changing to the build directory")
        );
        assert_eq!(
            definition_spec("py_build", &["%py_build(n:) %{__python}".into()]),
            Some("n:".into())
        );
    }

    #[test]
    fn options_are_completed_and_shown_as_the_signature() {
        let d = doc("%prep\n%autosetup -c -\n%autosetup -n foo\n");
        let opts = parse("a:cn:", &[]);
        let at = Position::new(1, 15);
        let call = call_at(&d, at).unwrap();
        let labels: Vec<String> =
            completions(&d, at, &call, &opts).into_iter().map(|i| i.label).collect();
        assert_eq!(labels, ["-a", "-n"]);
        let help = signature(&call, &opts);
        assert_eq!(help.signatures[0].label, "%autosetup [-a ARG] [-c] [-n ARG]");
        assert_eq!(help.active_parameter, None);
        // The argument of -n is typed.
        let call = call_at(&d, Position::new(2, 17)).unwrap();
        assert_eq!(signature(&call, &opts).active_parameter, Some(2));
        assert!(completions(&d, Position::new(2, 17), &call, &opts).is_empty());
    }
}
