//! The branches of the conditionals a build skips, faded like rust-analyzer's inactive code:
//! those of an `%if` whose condition is false, or after a branch that is taken.
//!
//! specls goes through the spec in order, as rpm does, and keeps the macros it defines. It
//! expands the macros of a condition, then evaluates it like rpm, with the macros of the spec,
//! the macros of the system it runs in, and the default options of `%bcond`: a `%{with x}`
//! without `%bcond`, which only a `--define` would set, is false. It reports only the
//! branches it is sure of: a macro defined with code, or in a branch it can't evaluate, leaves
//! the conditions using it unknown.

use std::cmp::Ordering;
use std::collections::HashMap;

use lsp_types::{Diagnostic, DiagnosticSeverity, DiagnosticTag, NumberOrString, Position, Range};
use tree_sitter::Node;

use crate::checks::{defined_by_rpmbuild, defines_dynamically};
use crate::document::Document;
use crate::links::TAG_MACROS;

pub const INACTIVE: &str = "inactive-code";

/// A macro, at a point of the spec.
#[derive(Clone, Debug, PartialEq)]
enum Macro {
    Value(String),
    /// Defined, with a value specls doesn't know, like one written with code.
    Opaque,
    /// Defined or not, as its definition is in a branch specls can't evaluate.
    Maybe,
    Undefined,
}

/// The diagnostics of the inactive branches of `doc`, with `rpm`, the macros rpm defines.
pub fn inactive(doc: &Document, rpm: &HashMap<String, Option<String>>) -> Vec<Diagnostic> {
    if defines_dynamically(doc) {
        return Vec::new();
    }
    let mut walk = Walk { doc, rpm, macros: HashMap::new(), found: Vec::new() };
    walk.macros.insert("_target_cpu".into(), walk.target_cpu());
    walk.visit(doc.tree.root_node(), true);
    walk.found
}

struct Walk<'a> {
    doc: &'a Document,
    rpm: &'a HashMap<String, Option<String>>,
    /// The macros the spec defined so far.
    macros: HashMap<String, Macro>,
    found: Vec<Diagnostic>,
}

impl Walk<'_> {
    /// Goes through `node` in order, defining its macros, `certain` when it is surely built.
    fn visit(&mut self, node: Node, certain: bool) {
        let doc = self.doc;
        let text = |node: Node| doc.node_text(node).trim().to_string();
        // The name of a parametric macro starts with its %, as in `%bcond_with tests`.
        let name =
            node.child_by_field_name("name").map(|n| text(n).trim_start_matches('%').to_string());
        match node.kind() {
            "if_statement" | "ifarch_statement" | "ifos_statement" => {
                return self.conditional(node, certain);
            }
            "changelog" => return,
            "macro_definition" => {
                let Some(name) = name else { return };
                let mut cursor = node.walk();
                let parametric =
                    node.named_children(&mut cursor).any(|c| c.kind() == "parametric_options");
                let start =
                    node.child_by_field_name("name").map_or(node.end_byte(), |n| n.end_byte());
                let value = self.doc.text[start..node.end_byte()].trim();
                let simple = !parametric && !value.contains('\n') && !value.ends_with('\\');
                let value = if simple { Macro::Value(value.into()) } else { Macro::Opaque };
                return self.define(name, value, certain);
            }
            "macro_undefinition" => {
                return name
                    .into_iter()
                    .for_each(|name| self.define(name, Macro::Undefined, certain));
            }
            "macro_parametric_expansion"
                if name.as_deref().is_some_and(|n| n.starts_with("bcond")) =>
            {
                // The default of %bcond is an expression, of one or more arguments.
                let mut cursor = node.walk();
                let mut args = node.children_by_field_name("argument", &mut cursor);
                let Some(option) = args.next() else { return };
                let default = args.next().map(|a| doc.text[a.start_byte()..node.end_byte()].trim());
                let value = match (name.as_deref(), default) {
                    (Some("bcond_with"), None) => Macro::Undefined,
                    (Some("bcond_without"), None) => Macro::Value("1".into()),
                    (Some("bcond"), Some(default)) => match self.condition(default).0 {
                        Some(true) => Macro::Value("1".into()),
                        Some(false) => Macro::Undefined,
                        None => Macro::Maybe,
                    },
                    _ => return,
                };
                return self.define(format!("with_{}", text(option)), value, certain);
            }
            "conditional_expansion" => {
                // %{!?name: %global name 1} defines it only when it was not.
                let Some(condition) = node.child_by_field_name("condition") else { return };
                let negated = node.child_by_field_name("operator").is_some();
                let certain = match self.defined(&text(condition)) {
                    Some(defined) if defined == negated => return,
                    Some(_) => certain,
                    None => false,
                };
                let mut cursor = node.walk();
                for child in node.named_children(&mut cursor).filter(|c| c.id() != condition.id()) {
                    self.visit(child, certain);
                }
                return;
            }
            "preamble_tag" => {
                let tag = node.named_child(0).map(|t| text(t).trim_end_matches(':').to_lowercase());
                let value = node.child_by_field_name("value").map(text);
                if let (Some(tag), Some(value)) = (tag, value)
                    && TAG_MACROS.contains(&tag.as_str())
                {
                    self.define(tag, Macro::Value(value), certain);
                }
                return;
            }
            _ => {}
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.visit(child, certain);
        }
    }

    fn define(&mut self, name: String, value: Macro, certain: bool) {
        self.macros.insert(name, if certain { value } else { Macro::Maybe });
    }

    fn lookup(&self, name: &str) -> Macro {
        if let Some(value) = self.macros.get(name) {
            return value.clone();
        }
        match self.rpm.get(name) {
            Some(Some(value)) => Macro::Value(value.clone()),
            Some(None) => Macro::Opaque,
            None if defined_by_rpmbuild(name) => Macro::Maybe,
            None => Macro::Undefined,
        }
    }

    fn defined(&self, name: &str) -> Option<bool> {
        match self.lookup(name) {
            Macro::Value(_) | Macro::Opaque => Some(true),
            Macro::Undefined => Some(false),
            Macro::Maybe => None,
        }
    }

    /// The architecture `%ifarch` tests: noarch when the main package is noarch, as rpm then
    /// parses the spec again for it, whatever the place of `BuildArch`. The tags of the
    /// subpackages are `package_tag` nodes.
    fn target_cpu(&self) -> Macro {
        fn build_archs<'t>(doc: &Document, node: Node<'t>, found: &mut Vec<Node<'t>>) {
            let tag =
                node.named_child(0).map(|t| doc.node_text(t).trim_end_matches(':').to_lowercase());
            if node.kind() == "preamble_tag"
                && tag.is_some_and(|t| t == "buildarch" || t == "buildarchitectures")
            {
                found.push(node);
            }
            let mut cursor = node.walk();
            for child in node.named_children(&mut cursor) {
                build_archs(doc, child, found);
            }
        }
        let root = self.doc.tree.root_node();
        let mut found = Vec::new();
        build_archs(self.doc, root, &mut found);
        let noarch = |node: &Node| {
            node.parent() == Some(root)
                && node
                    .child_by_field_name("value")
                    .is_some_and(|v| self.doc.node_text(v).trim() == "noarch")
        };
        match found.as_slice() {
            [] => self.lookup("_target_cpu"),
            tags if tags.iter().all(noarch) => Macro::Value("noarch".into()),
            _ => Macro::Maybe,
        }
    }

    /// Fades the branches of the conditional `node` that are surely skipped, and goes through
    /// the others, in order.
    fn conditional(&mut self, node: Node, certain: bool) {
        let mut cursor = node.walk();
        let Some(endif) = node.children(&mut cursor).find(|c| c.kind() == "%endif") else { return };
        let mut branches = vec![node];
        branches.extend(node.children_by_field_name("alternative", &mut cursor));
        // The branch surely taken before, or whether all those before are surely skipped.
        let mut taken: Option<String> = None;
        let mut skipped = true;
        for (i, branch) in branches.iter().enumerate() {
            let directive =
                self.doc.text[branch.start_byte()..].split_whitespace().next().unwrap_or("");
            let condition = branch.child_by_field_name("condition");
            let (value, why) = match condition {
                None if directive == "%else" => (Some(true), String::new()),
                None => (None, String::new()),
                Some(condition) => self.evaluate(directive, self.doc.node_text(condition).trim()),
            };
            let head = match condition {
                Some(condition) => {
                    format!("`{directive} {}`", self.doc.node_text(condition).trim())
                }
                None => format!("`{directive}`"),
            };
            let reason = match (&taken, value) {
                (Some(taken), _) => Some(format!("an earlier branch, {taken}, is taken")),
                (None, Some(false)) => Some(format!("{head} is false{why}")),
                _ => None,
            };
            let end = branches.get(i + 1).unwrap_or(&endif).start_position().row as u32;
            let start = branch.start_position().row as u32 + 1;
            if let Some(reason) = reason {
                if start < end {
                    let range = Range::new(Position::new(start, 0), Position::new(end, 0));
                    self.found.push(diagnostic(range, format!("code is inactive: {reason}")));
                }
                continue;
            }
            let active = skipped && value == Some(true);
            if active {
                taken = Some(head);
            }
            skipped &= value == Some(false);
            let mut cursor = branch.walk();
            let body = branch.named_children(&mut cursor).filter(|c| {
                Some(c.id()) != condition.map(|c| c.id())
                    && !branches.iter().any(|b| b.id() == c.id())
            });
            for child in body.collect::<Vec<_>>() {
                self.visit(child, certain && active);
            }
        }
    }

    /// Whether the condition `text` of `directive` holds, with the reason it doesn't.
    fn evaluate(&self, directive: &str, text: &str) -> (Option<bool>, String) {
        let target = |macro_name: &str, what: &str| {
            let Macro::Value(target) = self.lookup(macro_name) else {
                return (None, String::new());
            };
            let Some(names) = self.expand(text, 0) else { return (None, String::new()) };
            let negated = directive.ends_with("narch") || directive.ends_with("nos");
            let matched = names.split_whitespace().any(|name| name == target);
            (Some(matched != negated), format!(" for the target {what}, {target}"))
        };
        if directive.ends_with("arch") {
            target("_target_cpu", "architecture")
        } else if directive.ends_with("os") {
            target("_target_os", "OS")
        } else if !matches!(directive[1..].split(|c| !is_name_char(c)).next(), Some("if" | "elif"))
        {
            // The macros of ALT Linux, like `%if_with x`, test something else.
            (None, String::new())
        } else {
            self.condition(text)
        }
    }

    /// Whether the expression `text` is true, with its expansion.
    fn condition(&self, text: &str) -> (Option<bool>, String) {
        let Some(expanded) = self.expand(text, 0) else { return (None, String::new()) };
        let value = Expression::parse(&expanded).and_then(|v| v.truth());
        let why = if expanded == text { String::new() } else { format!(", as `{expanded}`") };
        (value, why)
    }

    /// `text` with its macros expanded, or `None` when one is unknown or needs code.
    fn expand(&self, text: &str, depth: usize) -> Option<String> {
        if depth > 20 {
            return None;
        }
        let mut out = String::new();
        let mut rest = text;
        while let Some(i) = rest.find('%') {
            out.push_str(&rest[..i]);
            rest = &rest[i + 1..];
            if let Some(after) = rest.strip_prefix('%') {
                out.push('%');
                rest = after;
                continue;
            }
            let (body, after) = match rest.strip_prefix('{') {
                Some(braced) => {
                    let end = closing(braced)?;
                    (&braced[..end], &braced[end + 1..])
                }
                None => {
                    let end = rest.find(|c: char| !is_name_char(c)).unwrap_or(rest.len());
                    (&rest[..end], &rest[end..])
                }
            };
            out.push_str(&self.expand_macro(body, depth)?);
            rest = after;
        }
        out.push_str(rest);
        Some(out)
    }

    /// The expansion of the macro `body`, written `%{body}`.
    fn expand_macro(&self, body: &str, depth: usize) -> Option<String> {
        let bool01 = |b: bool| if b { "1" } else { "0" }.to_string();
        let builtins = ["defined", "undefined", "with", "without"];
        if let Some((builtin, arg)) = body.split_once(' ').filter(|(b, _)| builtins.contains(b)) {
            let arg = self.expand(arg.trim(), depth + 1)?;
            return match builtin {
                "defined" => Some(bool01(self.defined(&arg)?)),
                "undefined" => Some(bool01(!self.defined(&arg)?)),
                "with" => Some(bool01(self.defined(&format!("with_{arg}"))?)),
                "without" => Some(bool01(!self.defined(&format!("with_{arg}"))?)),
                _ => None,
            };
        }
        let (flags, body) =
            body.split_at(body.find(|c| c != '!' && c != '?').unwrap_or(body.len()));
        let (name, alternative) = match body.split_once(':') {
            Some((name, alternative)) => (name, Some(alternative)),
            None => (body, None),
        };
        if name.is_empty() || !name.chars().all(is_name_char) || flags.matches('?').count() > 1 {
            return None;
        }
        if flags.contains('?') {
            if self.defined(name)? == flags.contains('!') {
                return Some(String::new());
            }
            if let Some(alternative) = alternative {
                return self.expand(alternative, depth + 1);
            }
            if flags.contains('!') {
                return Some(String::new());
            }
        } else if !flags.is_empty() || alternative.is_some() {
            return None;
        }
        match self.lookup(name) {
            Macro::Value(value) => self.expand(&value, depth + 1),
            _ => None,
        }
    }
}

/// Whether no build reads `node`, whatever its options and its system: conditions without a macro
/// skip it, like `%if 0`.
pub fn never_read(doc: &Document, node: Node) -> bool {
    let value = |branch: Node| {
        let directive =
            doc.text[branch.start_byte()..].split(|c| c != '%' && !is_name_char(c)).next();
        let text = doc.node_text(branch.child_by_field_name("condition")?).trim();
        if !matches!(directive, Some("%if" | "%elif")) || text.contains('%') {
            return None;
        }
        Expression::parse(text)?.truth()
    };
    let mut child = node;
    while let Some(parent) = child.parent() {
        let mut cursor = parent.walk();
        let others: Vec<_> = parent.children_by_field_name("alternative", &mut cursor).collect();
        let skipped = match others.iter().position(|other| *other == child) {
            Some(i) => [&[parent], &others[..i]].concat().iter().any(|b| value(*b) == Some(true)),
            None => value(parent) == Some(false),
        };
        if skipped {
            return true;
        }
        child = parent;
    }
    false
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The index of the brace closing `text`, after its opening one.
pub fn closing(text: &str) -> Option<usize> {
    let mut depth = 0;
    for (i, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' if depth == 0 => return Some(i),
            '}' => depth -= 1,
            _ => {}
        }
    }
    None
}

fn diagnostic(range: Range, message: String) -> Diagnostic {
    Diagnostic {
        range,
        severity: Some(DiagnosticSeverity::HINT),
        code: Some(NumberOrString::String(INACTIVE.into())),
        source: Some("specls".into()),
        message,
        tags: Some(vec![DiagnosticTag::UNNECESSARY]),
        ..Default::default()
    }
}

/// A value of rpm's expressions.
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Int(i64),
    Str(String),
    Version(String),
}

impl Value {
    /// Whether rpm takes it as true: a version is an error.
    fn truth(&self) -> Option<bool> {
        match self {
            Value::Int(n) => Some(*n != 0),
            Value::Str(s) => Some(!s.is_empty()),
            Value::Version(_) => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Value(Value),
    Op(&'static str),
}

const OPERATORS: [&str; 17] =
    ["&&", "||", "==", "!=", "<=", ">=", "<", ">", "+", "-", "*", "/", "!", "(", ")", "?", ":"];

/// rpm's expressions, with their precedences. A bare word, an error for rpm, makes the expression
/// unknown, and so do `&&` and `||` mixed without parentheses, whose precedences changed.
struct Expression {
    tokens: Vec<Token>,
    next: usize,
}

impl Expression {
    fn parse(text: &str) -> Option<Value> {
        let mut tokens = Vec::new();
        let mut rest = text.trim_start();
        while !rest.is_empty() {
            let quoted = |s: &str| s.find('"').map(|end| (s[..end].to_string(), end + 1));
            if let Some((s, end)) = rest.strip_prefix("v\"").and_then(quoted) {
                tokens.push(Token::Value(Value::Version(s)));
                rest = &rest[2 + end..];
            } else if let Some((s, end)) = rest.strip_prefix('"').and_then(quoted) {
                tokens.push(Token::Value(Value::Str(s)));
                rest = &rest[1 + end..];
            } else if rest.starts_with(|c: char| c.is_ascii_digit()) {
                let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
                tokens.push(Token::Value(Value::Int(rest[..end].parse().ok()?)));
                rest = &rest[end..];
            } else {
                let op = OPERATORS.iter().find(|op| rest.starts_with(**op))?;
                tokens.push(Token::Op(op));
                rest = &rest[op.len()..];
            }
            rest = rest.trim_start();
        }
        let mut expression = Expression { tokens, next: 0 };
        let value = expression.ternary()?;
        (expression.next == expression.tokens.len()).then_some(value)
    }

    fn eat(&mut self, ops: &[&'static str]) -> Option<&'static str> {
        match self.tokens.get(self.next) {
            Some(Token::Op(op)) if ops.contains(op) => {
                self.next += 1;
                Some(op)
            }
            _ => None,
        }
    }

    fn ternary(&mut self) -> Option<Value> {
        let condition = self.logical()?;
        if self.eat(&["?"]).is_none() {
            return Some(condition);
        }
        let then = self.ternary()?;
        self.eat(&[":"])?;
        let otherwise = self.ternary()?;
        Some(if condition.truth()? { then } else { otherwise })
    }

    fn logical(&mut self) -> Option<Value> {
        let mut left = self.relational()?;
        let mut first = None;
        while let Some(op) = self.eat(&["&&", "||"]) {
            if *first.get_or_insert(op) != op {
                return None;
            }
            let right = self.relational()?;
            let (Value::Int(l), Value::Int(r)) = (&left, &right) else { return None };
            left = Value::Int(i64::from(if op == "&&" {
                *l != 0 && *r != 0
            } else {
                *l != 0 || *r != 0
            }));
        }
        Some(left)
    }

    fn relational(&mut self) -> Option<Value> {
        let mut left = self.additive()?;
        while let Some(op) = self.eat(&["==", "!=", "<=", ">=", "<", ">"]) {
            let right = self.additive()?;
            let order = match (&left, &right) {
                (Value::Int(l), Value::Int(r)) => l.cmp(r),
                (Value::Str(l), Value::Str(r)) => l.cmp(r),
                (Value::Version(l), Value::Version(r)) => rpmvercmp(l, r),
                _ => return None,
            };
            let holds = match op {
                "==" => order.is_eq(),
                "!=" => order.is_ne(),
                "<=" => order.is_le(),
                ">=" => order.is_ge(),
                "<" => order.is_lt(),
                _ => order.is_gt(),
            };
            left = Value::Int(i64::from(holds));
        }
        Some(left)
    }

    fn additive(&mut self) -> Option<Value> {
        let mut left = self.multiplicative()?;
        while let Some(op) = self.eat(&["+", "-"]) {
            left = match (left, self.multiplicative()?, op) {
                (Value::Int(l), Value::Int(r), "+") => Value::Int(l.checked_add(r)?),
                (Value::Int(l), Value::Int(r), _) => Value::Int(l.checked_sub(r)?),
                (Value::Str(l), Value::Str(r), "+") => Value::Str(l + &r),
                _ => return None,
            };
        }
        Some(left)
    }

    fn multiplicative(&mut self) -> Option<Value> {
        let mut left = self.unary()?;
        while let Some(op) = self.eat(&["*", "/"]) {
            let (Value::Int(l), Value::Int(r)) = (left, self.unary()?) else { return None };
            left = Value::Int(if op == "*" { l.checked_mul(r)? } else { l.checked_div(r)? });
        }
        Some(left)
    }

    fn unary(&mut self) -> Option<Value> {
        match self.eat(&["!", "-", "("]) {
            Some("!") => match self.unary()? {
                Value::Int(n) => Some(Value::Int(i64::from(n == 0))),
                _ => None,
            },
            Some("-") => match self.unary()? {
                Value::Int(n) => Some(Value::Int(n.checked_neg()?)),
                _ => None,
            },
            Some(_) => {
                let value = self.ternary()?;
                self.eat(&[")"]).map(|_| value)
            }
            None => match self.tokens.get(self.next)? {
                Token::Value(value) => {
                    self.next += 1;
                    Some(value.clone())
                }
                Token::Op(_) => None,
            },
        }
    }
}

/// rpm's comparison of versions, `rpmvercmp`: by segments of digits or letters, with `~` before
/// anything and `^` after the end only.
pub fn rpmvercmp(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    let separator = |c: char| !c.is_ascii_alphanumeric() && c != '~' && c != '^';
    loop {
        a = a.trim_start_matches(separator);
        b = b.trim_start_matches(separator);
        if let (Some(ra), Some(rb)) = (a.strip_prefix('~'), b.strip_prefix('~')) {
            (a, b) = (ra, rb);
            continue;
        }
        if a.starts_with('~') || b.starts_with('~') {
            return if a.starts_with('~') { Ordering::Less } else { Ordering::Greater };
        }
        if let (Some(ra), Some(rb)) = (a.strip_prefix('^'), b.strip_prefix('^')) {
            (a, b) = (ra, rb);
            continue;
        }
        if a.starts_with('^') {
            return if b.is_empty() { Ordering::Greater } else { Ordering::Less };
        }
        if b.starts_with('^') {
            return if a.is_empty() { Ordering::Less } else { Ordering::Greater };
        }
        if a.is_empty() || b.is_empty() {
            break;
        }
        let numeric = a.starts_with(|c: char| c.is_ascii_digit());
        let kind = |c: char| if numeric { c.is_ascii_digit() } else { c.is_ascii_alphabetic() };
        let (sa, sb) = (
            &a[..a.find(|c| !kind(c)).unwrap_or(a.len())],
            &b[..b.find(|c| !kind(c)).unwrap_or(b.len())],
        );
        if sb.is_empty() {
            return if numeric { Ordering::Greater } else { Ordering::Less };
        }
        let order = if numeric {
            let (na, nb) = (sa.trim_start_matches('0'), sb.trim_start_matches('0'));
            na.len().cmp(&nb.len()).then_with(|| na.cmp(nb))
        } else {
            sa.cmp(sb)
        };
        if order.is_ne() {
            return order;
        }
        (a, b) = (&a[sa.len()..], &b[sb.len()..]);
    }
    match (a.is_empty(), b.is_empty()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Less,
        (false, _) => Ordering::Greater,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::tests::doc;

    /// The lines of the inactive branches, with their messages, on a Fedora 42 for x86_64.
    fn inactive_lines(text: &str) -> Vec<(u32, u32, String)> {
        let rpm: HashMap<String, Option<String>> = [
            ("fedora", Some("42")),
            ("_vendor", Some("redhat")),
            ("_target_cpu", Some("x86_64")),
            ("_target_os", Some("linux")),
            ("ix86", Some("i386 i686")),
            ("dist", None),
        ]
        .map(|(name, value)| (name.into(), value.map(str::to_string)))
        .into();
        inactive(&doc(text), &rpm)
            .into_iter()
            .map(|d| (d.range.start.line, d.range.end.line, d.message))
            .collect()
    }

    #[test]
    fn branches_after_a_false_condition_or_a_taken_branch_are_inactive() {
        let found = inactive_lines(
            "\
Name: x
%if 0%{?rhel} >= 9
Requires: a
%elif \"%{_vendor}\" == \"redhat\"
Requires: b
%else
Requires: c
Requires: d
%endif
",
        );
        assert_eq!(
            found,
            [
                (2, 3, "code is inactive: `%if 0%{?rhel} >= 9` is false, as `0 >= 9`".into()),
                (
                    6,
                    8,
                    "code is inactive: an earlier branch, `%elif \"%{_vendor}\" == \"redhat\"`, \
                     is taken"
                        .into()
                ),
            ]
        );
    }

    #[test]
    fn bcond_defaults_and_spec_macros_are_followed_in_order() {
        let found = inactive_lines(
            "\
%bcond_with tests
%bcond_without docs
%bcond lto 0%{?fedora}
%global major 2
%if %{with tests} || %{without docs} || %{without lto}
Requires: a
%endif
%if %{major} > 1 && %{defined major}
Requires: b
%endif
%global major 1
%if %{major} > 1
Requires: c
%endif
%if %{with undeclared}
Requires: d
%endif
%if \"%{?major:set it}\" != \"set it\"
Requires: e
%endif
",
        );
        let lines: Vec<u32> = found.iter().map(|f| f.0).collect();
        assert_eq!(lines, [5, 12, 15, 18]);
    }

    #[test]
    fn architectures_and_systems_are_those_of_the_target() {
        let text = "\
%ifarch %{ix86}
Requires: a
%endif
%ifnarch s390x
Requires: b
%endif
%ifos linux
Requires: c
%endif
%package sub
Summary: s
%ifarch noarch
Requires: d
%endif
";
        let found = inactive_lines(text);
        assert_eq!(
            found[0],
            (
                1,
                2,
                "code is inactive: `%ifarch %{ix86}` is false for the target architecture, x86_64"
                    .into()
            )
        );
        assert_eq!(found.iter().map(|f| f.0).collect::<Vec<_>>(), [1, 12]);
        // rpm parses the spec again for noarch.
        let noarch = inactive_lines(&format!("Name: x\nBuildArch: noarch\n{text}"));
        assert_eq!(noarch.iter().map(|f| f.0).collect::<Vec<_>>(), [3]);
    }

    #[test]
    fn the_conditionals_of_alt_linux_are_unknown() {
        let text = "%define a 0\n%if_enabled %a\nx\n%else\ny\n%endif\n%ifdef 0\nx\n%endif\n%Nif_ver_lt 0\nx\n%endif\n";
        assert!(inactive_lines(text).is_empty());
        assert_eq!(inactive_lines("%if(0)\nx\n%endif\n").len(), 1);
    }

    #[test]
    fn unknown_conditions_are_not_reported() {
        let found = inactive_lines(
            "\
%if 0%{?SOURCE1}
%global maybe 1
%endif
%if %{dist} == \".fc42\"
Requires: b
%endif
%if 0%{?maybe}
Requires: c
%endif
%if 0%{?fedora} || 0 && 1
Requires: d
%endif
%if foo == bar
Requires: e
%endif
%if %{lua: print(1)}
Requires: f
%endif
",
        );
        assert_eq!(found, []);
    }

    #[test]
    fn nested_and_definition_guarded_conditions() {
        let found = inactive_lines(
            "\
%{!?pyver: %global pyver 3}
%{!?fedora: %global fedora 1}
%if 0%{?fedora} == 42 && %{pyver} == 3
%if 0%{?rhel}
Requires: a
%endif
%else
%if 1
Requires: b
%endif
%endif
",
        );
        assert_eq!(found.iter().map(|f| (f.0, f.1)).collect::<Vec<_>>(), [(4, 5), (7, 10)]);
    }

    #[test]
    fn expressions_are_evaluated_like_rpm() {
        let eval = |text: &str| Expression::parse(text).and_then(|v| v.truth());
        assert_eq!(eval("(1 + 2) * 3 > 8"), Some(true));
        assert_eq!(eval("!0 && 2 - 3 < 0"), Some(true));
        assert_eq!(eval("\"a\" + \"b\" == \"ab\""), Some(true));
        assert_eq!(eval("1 ? 0 : 1"), Some(false));
        assert_eq!(eval("v\"1.10\" > v\"1.9\""), Some(true));
        assert_eq!(eval("042 == 42"), Some(true));
        assert_eq!(eval("1 / 0"), None);
        assert_eq!(eval("1 == \"1\""), None);
        assert_eq!(eval("1 || 0 && 0"), None);
        assert_eq!(eval(""), None);
    }

    #[test]
    fn versions_compare_like_rpmvercmp() {
        let cases = [
            ("1.0", "1.0", Ordering::Equal),
            ("1.10", "1.9", Ordering::Greater),
            ("1.0~rc1", "1.0", Ordering::Less),
            ("1.0^git1", "1.0", Ordering::Greater),
            ("1.0^git1", "1.0.1", Ordering::Less),
            ("1.0a", "1.0", Ordering::Greater),
            ("1.a", "1.1", Ordering::Less),
            ("001", "1", Ordering::Equal),
        ];
        for (a, b, order) in cases {
            assert_eq!(rpmvercmp(a, b), order, "{a} {b}");
        }
    }
}
