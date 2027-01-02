use std::{
    ops::{Deref, Range},
    sync::Arc,
};

use gix::error::{OptionExt, Result, ResultExt, bail, message};
use tree_sitter::Node;

use super::Language;

#[derive(Debug)]
pub(super) struct Content {
    source: Arc<str>,
    range: Range<usize>,
    body: Range<usize>,
}

impl Content {
    fn new(source: &Arc<str>, range: Range<usize>) -> Self {
        Self {
            source: Arc::clone(source),
            body: range.end..range.end,
            range,
        }
    }

    pub(super) fn same_shell(&self, other: &Self) -> bool {
        self.source[self.range.start..self.body.start] == other.source[other.range.start..other.body.start]
            && self.source[self.body.end..self.range.end] == other.source[other.body.end..other.range.end]
    }
}

impl Deref for Content {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.source[self.range.clone()]
    }
}

impl PartialEq for Content {
    fn eq(&self, other: &Self) -> bool {
        self.deref() == other.deref()
    }
}

#[cfg(test)]
impl From<&str> for Content {
    fn from(text: &str) -> Self {
        Self::new(&Arc::from(text), 0..text.len())
    }
}

#[derive(Debug)]
pub(super) struct Item {
    pub kind: &'static str,
    pub name: String,
    pub header: String,
    pub footer: String,
    pub content: Content,
    pub children: Vec<Item>,
    pub test_only: bool,
    pub contains_tests: bool,
    pub parameters: Option<Box<Parameters>>,
}

#[derive(Debug)]
pub(super) struct Parameters {
    pub header: Range<usize>,
    pub values: Vec<Parameter>,
}

#[derive(Debug)]
pub(super) struct Parameter {
    range: Range<usize>,
    redacted: Option<String>,
}

impl Parameter {
    pub(super) fn raw<'a>(&self, item: &'a Item) -> &'a str {
        &item.content.source[self.range.clone()]
    }

    pub(super) fn display<'a>(&'a self, item: &'a Item) -> &'a str {
        self.redacted.as_deref().unwrap_or_else(|| self.raw(item))
    }
}

pub(super) fn parse(source: &str, language: Language) -> Result<Vec<Item>> {
    if language == Language::Python && indented_too_deeply(source) {
        bail!(message("Python input is indented too deeply to parse"));
    }
    let source: Arc<str> = Arc::from(source);
    let grammar = match language {
        Language::Rust => tree_sitter_rust::LANGUAGE,
        Language::Python => tree_sitter_python::LANGUAGE,
        Language::Toml => tree_sitter_toml_ng::LANGUAGE,
        Language::Markdown => tree_sitter_md::LANGUAGE,
    };
    let mut parser = tree_sitter::Parser::new();
    parser
        .set_language(&grammar.into())
        .or_raise(|| message("Could not load the structural diff grammar"))?;
    let tree = parser
        .parse(source.as_bytes(), None)
        .ok_or_raise(|| message("Could not parse the structural diff input"))?;
    if tree.root_node().has_error() {
        bail!(message(
            "Input contains syntax errors; refusing to display potentially non-structural code"
        ));
    }
    // TOML values aren't outlined, and Markdown can't be nested deeply enough to overflow the stack.
    if matches!(language, Language::Rust | Language::Python) && nested_too_deeply(tree.root_node()) {
        bail!(message("Input is nested too deeply to outline"));
    }
    Ok(match language {
        Language::Rust => rust_children(tree.root_node(), &source),
        Language::Python => python(tree.root_node(), &source),
        Language::Toml => toml_children(tree.root_node(), &source),
        Language::Markdown => markdown(tree.root_node(), &source),
    })
}

/// Whether `source` could have enough indentation levels to crash `tree-sitter-python`.
///
/// With 384 or more levels, its scanner can write past the end of a buffer, which aborts the process.
/// Each level is at least a column wider than the one around it, so at most 256 levels fit in 256 columns,
/// and every further level needs a wider run of whitespace of its own. So a few wider runs are harmless.
// TODO: remove this once there is a release with https://github.com/tree-sitter/tree-sitter-python/pull/351.
fn indented_too_deeply(source: &str) -> bool {
    const MAX_COLUMNS: usize = 256;
    const MAX_WIDER_RUNS: usize = 100;
    // The scanner adds up indentation across line continuations.
    let source = source.replace("\\\r\n", "").replace("\\\n", "");
    let wider_runs = source.split(|c| !matches!(c, ' ' | '\t')).filter(|blank| {
        let columns: usize = blank.bytes().map(|b| if b == b'\t' { 8 } else { 1 }).sum();
        columns > MAX_COLUMNS
    });
    wider_runs.count() > MAX_WIDER_RUNS
}

/// Whether recursing into nodes below `root`, or into items made from them, could overflow the stack.
///
/// Function bodies aren't outlined, so their often deep expressions don't count.
fn nested_too_deeply(root: Node<'_>) -> bool {
    const MAX_DEPTH: usize = 256;
    let mut cursor = root.walk();
    let mut parents = Vec::new();
    loop {
        let kind = cursor.node().kind();
        let outlined = kind != "block" || parents.last() == Some(&"class_definition");
        if outlined && cursor.goto_first_child() {
            parents.push(kind);
            if parents.len() > MAX_DEPTH {
                return true;
            }
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return false;
            }
            parents.pop();
        }
    }
}

fn rust_children(parent: Node<'_>, source: &Arc<str>) -> Vec<Item> {
    let mut items = Vec::new();
    let mut attributes = Vec::new();
    let tuple = parent.kind() == "ordered_field_declaration_list";
    let mut visibility = None;
    let test_only = inner_test_only(parent, source);
    let mut cursor = parent.walk();
    for node in parent.named_children(&mut cursor) {
        if node.kind() == "attribute_item" {
            attributes.push(node);
            continue;
        }
        if tuple && node.kind() == "visibility_modifier" {
            visibility = Some(node);
            continue;
        }
        if matches!(node.kind(), "line_comment" | "block_comment") {
            continue;
        }
        let mut item = if tuple {
            tuple_field(node, visibility.take(), source)
        } else {
            let Some(item) = rust_item(node, source) else {
                continue;
            };
            item
        };
        item.test_only |= test_only || attributes.iter().any(|attribute| test_attribute(*attribute, source));
        if let Some(first) = attributes.first() {
            item.content.range = first.start_byte()..node.end_byte();
            let header_len = item.header.len();
            item.header = attributes
                .iter()
                .map(|attribute| indented(source, *attribute, attribute.byte_range()))
                .chain(std::iter::once(item.header))
                .collect::<Vec<_>>()
                .join("\n");
            if let Some(parameters) = &mut item.parameters {
                let prefix = item.header.len() - header_len;
                parameters.header.start += prefix;
                parameters.header.end += prefix;
            }
            attributes.clear();
        }
        item.contains_tests = item.test_only || item.children.iter().any(|child| child.contains_tests);
        items.push(item);
    }
    items
}

fn tuple_field(node: Node<'_>, visibility: Option<Node<'_>>, source: &Arc<str>) -> Item {
    let start = visibility.map_or(node.start_byte(), |visibility| visibility.start_byte());
    let mut header = indented(source, node, start..node.end_byte());
    if source.as_bytes().get(node.end_byte()) == Some(&b',') {
        header.push(',');
    }
    Item {
        kind: "field",
        // Tuple fields are positional; filtering must not retain test-field indices.
        name: String::new(),
        header,
        footer: String::new(),
        content: Content::new(source, start..node.end_byte()),
        children: Vec::new(),
        test_only: false,
        contains_tests: false,
        parameters: None,
    }
}

fn inner_test_only(parent: Node<'_>, source: &str) -> bool {
    let mut cursor = parent.walk();
    parent
        .named_children(&mut cursor)
        .any(|node| node.kind() == "inner_attribute_item" && test_attribute(node, source))
}

fn test_attribute(node: Node<'_>, source: &str) -> bool {
    let Some(attribute) = node.named_child(0) else {
        return false;
    };
    let Some(path) = attribute.named_child(0) else {
        return false;
    };
    let path = text(source, path);
    if matches!(path.rsplit("::").next(), Some("test" | "bench")) {
        return true;
    }
    if path != "cfg" {
        return false;
    }
    let Some(arguments) = attribute.child_by_field_name("arguments") else {
        return false;
    };
    let mut cursor = arguments.walk();
    let tokens: Vec<_> = arguments
        .named_children(&mut cursor)
        .filter(|node| !matches!(node.kind(), "line_comment" | "block_comment"))
        .collect();
    cfg_without_tests(&tokens, source, 32) == Some(false)
}

// Predicates that are unknown, or nested beyond `max_depth`, must not hide potentially production code.
fn cfg_without_tests(tokens: &[Node<'_>], source: &str, max_depth: usize) -> Option<bool> {
    let max_depth = max_depth.checked_sub(1)?;
    if let [name] = tokens {
        return (text(source, *name) == "test").then_some(false);
    }
    let [name, arguments] = tokens else {
        return None;
    };
    if name.kind() != "identifier" || arguments.kind() != "token_tree" {
        return None;
    }
    let mut cursor = arguments.walk();
    let children: Vec<_> = arguments
        .children(&mut cursor)
        .filter(|node| !matches!(node.kind(), "line_comment" | "block_comment"))
        .collect();
    let children = children.get(1..children.len().saturating_sub(1))?;
    let mut values = children
        .split(|node| node.kind() == ",")
        .filter(|tokens| !tokens.is_empty())
        .map(|tokens| cfg_without_tests(tokens, source, max_depth));
    match text(source, *name) {
        "all" | "any" => {
            let decisive = text(source, *name) == "any";
            let mut known = true;
            for value in values {
                match value {
                    Some(value) if value == decisive => return Some(decisive),
                    None => known = false,
                    _ => {}
                }
            }
            known.then_some(!decisive)
        }
        "not" => {
            let value = values.next()?;
            if values.next().is_some() {
                return None;
            }
            value.map(|value| !value)
        }
        _ => None,
    }
}

fn rust_item(node: Node<'_>, source: &Arc<str>) -> Option<Item> {
    let kind = match node.kind() {
        "function_item" | "function_signature_item" => "function",
        "struct_item" => "struct",
        "union_item" => "union",
        "enum_item" => "enum",
        "enum_variant" => "variant",
        "field_declaration" => "field",
        "impl_item" => "impl",
        "trait_item" => "trait",
        "mod_item" => "module",
        "const_item" => "const",
        "static_item" => "static",
        "type_item" | "associated_type" => "type",
        "use_declaration" => "use",
        "macro_definition" | "macro_invocation" => "macro",
        "extern_crate_declaration" | "foreign_mod_item" => "extern",
        "inner_attribute_item" => "attribute",
        _ => return None,
    };
    let name = node
        .child_by_field_name("name")
        .or_else(|| node.child_by_field_name("macro"))
        .map_or_else(
            || match kind {
                "impl" => ["trait", "type"]
                    .into_iter()
                    .filter_map(|field| node.child_by_field_name(field))
                    .map(|part| sanitized(source, part, part.byte_range()))
                    .collect::<Vec<_>>()
                    .join(" for "),
                "extern" => sanitized(
                    source,
                    node,
                    node.start_byte()
                        ..node
                            .child_by_field_name("body")
                            .map_or(node.end_byte(), |body| body.start_byte()),
                )
                .trim_end()
                .to_owned(),
                _ => sanitized(source, node, node.byte_range()),
            },
            |name| text(source, name).to_owned(),
        );
    let mut item = Item {
        kind,
        name,
        header: String::new(),
        footer: String::new(),
        content: Content::new(source, node.byte_range()),
        children: Vec::new(),
        test_only: false,
        contains_tests: false,
        parameters: None,
    };
    if node.kind() == "macro_definition" {
        let name = node.child_by_field_name("name")?;
        item.header = indented(source, node, node.start_byte()..name.end_byte()) + " { … }";
    } else if kind == "function" {
        let body = node.child_by_field_name("body");
        let end = body.map_or(node.end_byte(), |body| body.start_byte());
        item.test_only = body.is_some_and(|body| inner_test_only(body, source));
        if let Some(parameters) = node.child_by_field_name("parameters") {
            item.header = indented(source, node, node.start_byte()..parameters.start_byte());
            let start = item.header.len();
            item.header
                .push_str(&sanitized(source, parameters, parameters.byte_range()));
            item.parameters = Some(Box::new(Parameters {
                header: start..item.header.len(),
                values: rust_parameters(parameters, source),
            }));
            item.header
                .push_str(&sanitized(source, node, parameters.end_byte()..end));
        } else {
            item.header = indented(source, node, node.start_byte()..end);
        }
        if body.is_some() {
            item.header.push_str("{ … }");
        }
    } else if let Some(body) = node.child_by_field_name("body") {
        item.test_only = inner_test_only(body, source);
        item.content.body = body.start_byte() + 1..body.end_byte() - 1;
        item.header = indented(source, node, node.start_byte()..body.start_byte() + 1);
        let closing_prefix = &source[body.end_byte() - body.end_position().column..body.end_byte() - 1];
        item.footer = format!(
            "{}{}",
            if closing_prefix.chars().rev().all(char::is_whitespace) {
                closing_prefix.to_owned()
            } else {
                indentation(source, node)
            },
            sanitized(source, node, body.end_byte() - 1..node.end_byte())
        );
        item.children = rust_children(body, source);
    } else {
        item.header = indented(source, node, node.byte_range());
    }
    if matches!(kind, "field" | "variant") && source.as_bytes().get(node.end_byte()) == Some(&b',') {
        if item.footer.is_empty() {
            item.header.push(',');
        } else {
            item.footer.push(',');
        }
    }
    Some(item)
}

fn rust_parameters(parameters: Node<'_>, source: &str) -> Vec<Parameter> {
    let mut values = Vec::new();
    let mut attribute = None;
    let mut cursor = parameters.walk();
    for child in parameters.children(&mut cursor) {
        match child.kind() {
            "(" | ")" | "," | "line_comment" | "block_comment" => continue,
            "attribute_item" => {
                attribute = Some(child);
            }
            _ => {
                let attribute = attribute.take();
                let range = attribute.map_or(child.start_byte(), |attribute| attribute.start_byte())..child.end_byte();
                let display = sanitized(source, child, child.byte_range());
                let display = if let Some(attribute) = attribute {
                    format!("{} {display}", sanitized(source, attribute, attribute.byte_range()))
                } else {
                    display
                };
                values.push(Parameter {
                    redacted: (display != source[range.clone()]).then_some(display),
                    range,
                });
            }
        }
    }
    values
}

/// Outline the Python file `source`, whose syntax tree starts at `root`.
///
/// Statements that aren't outlined have no item that could be marked as changed, so gather them into one. That can't tell
/// if they moved past a declaration, but an item for each run of them would mark unchanged code as changed whenever a
/// declaration is added in between.
fn python(root: Node<'_>, source: &Arc<str>) -> Vec<Item> {
    let mut items = Vec::new();
    let mut other = Vec::new();
    let mut cursor = root.walk();
    for node in root.named_children(&mut cursor) {
        if let Some(item) = python_item(node, source) {
            items.push(item);
        } else if !node.is_extra() {
            // Everything but comments and line continuations.
            other.push(text(source, node));
        }
    }
    if !other.is_empty() {
        let other: Arc<str> = other.join("\n").into();
        items.insert(0, labeled("(top-level code)", Content::new(&other, 0..other.len())));
    }
    items
}

fn python_children(parent: Node<'_>, source: &Arc<str>) -> Vec<Item> {
    let mut cursor = parent.walk();
    parent
        .named_children(&mut cursor)
        .filter_map(|node| python_item(node, source))
        .collect()
}

fn python_item(node: Node<'_>, source: &Arc<str>) -> Option<Item> {
    let definition = node.child_by_field_name("definition").unwrap_or(node);
    let mut cursor = definition.walk();
    let (kind, name, header, children) = match definition.kind() {
        "class_definition" | "function_definition" => {
            let kind = if definition.kind() == "class_definition" {
                "class"
            } else {
                "function"
            };
            let name = definition.child_by_field_name("name")?;
            let colon = definition.children(&mut cursor).find(|child| child.kind() == ":")?;
            let mut header = indented(source, node, node.start_byte()..colon.end_byte());
            let children = if kind == "class" {
                python_children(definition.child_by_field_name("body")?, source)
            } else {
                header.push_str(" …");
                Vec::new()
            };
            (kind, name, header, children)
        }
        "expression_statement" => {
            let assignment = definition.named_child(0).filter(|node| node.kind() == "assignment")?;
            let name = assignment
                .child_by_field_name("left")
                .filter(|node| node.kind() == "identifier")?;
            let mut cursor = assignment.walk();
            let equals = assignment.children(&mut cursor).find(|child| child.kind() == "=");
            let end = equals.map_or(assignment.end_byte(), |equals| equals.end_byte());
            let mut header = indented(source, node, node.start_byte()..end);
            if equals.is_some() {
                header.push_str(" …");
            }
            ("binding", name, header, Vec::new())
        }
        _ => return None,
    };
    Some(Item {
        kind,
        name: text(source, name).to_owned(),
        header,
        footer: String::new(),
        content: Content::new(source, node.byte_range()),
        children,
        test_only: false,
        contains_tests: false,
        parameters: None,
    })
}

fn toml_children(parent: Node<'_>, source: &Arc<str>) -> Vec<Item> {
    let mut cursor = parent.walk();
    parent
        .named_children(&mut cursor)
        .filter_map(|node| {
            let table = matches!(node.kind(), "table" | "table_array_element");
            if !table && node.kind() != "pair" {
                return None;
            }
            let key = node.named_child(0)?;
            let header = if table {
                let close = if node.kind() == "table" { "]" } else { "]]" };
                let end = source[key.end_byte()..node.end_byte()].find(close)? + key.end_byte() + close.len();
                format!("{}{}", indentation(source, node), &source[node.start_byte()..end])
            } else {
                let value = node.named_child(1)?;
                format!(
                    "{}{}…",
                    indentation(source, node),
                    &source[node.start_byte()..value.start_byte()]
                )
            };
            Some(Item {
                kind: if table { "table" } else { "key" },
                name: text(source, key).to_owned(),
                header,
                footer: String::new(),
                content: Content::new(source, node.byte_range()),
                children: if table { toml_children(node, source) } else { Vec::new() },
                test_only: false,
                contains_tests: false,
                parameters: None,
            })
        })
        .collect()
}

fn markdown(root: Node<'_>, source: &Arc<str>) -> Vec<Item> {
    let mut headings = Vec::new();
    markdown_headings(root, &mut headings);
    let mut items = Vec::new();
    let preamble = &source[..headings
        .first()
        .map_or(source.len(), |heading| line_start(source, heading.start_byte()))];
    if !preamble.trim().is_empty() {
        items.push(labeled("(document)", Content::new(source, 0..preamble.len())));
    }
    items.extend(markdown_items(&headings, source, source.len()));
    items
}

/// An item for `content` without a declaration of its own, shown only as `label`.
fn labeled(label: &'static str, content: Content) -> Item {
    Item {
        kind: label,
        name: label.into(),
        header: label.into(),
        footer: String::new(),
        content,
        children: Vec::new(),
        test_only: false,
        contains_tests: false,
        parameters: None,
    }
}

fn markdown_headings<'a>(node: Node<'a>, headings: &mut Vec<Node<'a>>) {
    if matches!(node.kind(), "atx_heading" | "setext_heading") {
        headings.push(node);
    } else {
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            markdown_headings(child, headings);
        }
    }
}

fn markdown_items(mut headings: &[Node<'_>], source: &Arc<str>, end: usize) -> Vec<Item> {
    let mut items = Vec::new();
    while let Some((&heading, tail)) = headings.split_first() {
        let next = tail
            .iter()
            .position(|next| heading_level(*next) <= heading_level(heading))
            .map_or(headings.len(), |position| position + 1);
        let section_end = headings
            .get(next)
            .map_or(end, |next| line_start(source, next.start_byte()));
        let mut cursor = heading.walk();
        let header_end = heading
            .named_children(&mut cursor)
            .filter(|child| child.kind() != "block_continuation")
            .last()
            .map_or(heading.end_byte(), |child| child.end_byte());
        items.push(Item {
            kind: "heading",
            name: heading
                .child_by_field_name("heading_content")
                .map(|content| {
                    let mut cursor = content.walk();
                    let end = content
                        .named_children(&mut cursor)
                        .filter(|child| child.kind() != "block_continuation")
                        .last()
                        .map_or(content.end_byte(), |child| child.end_byte());
                    source[content.start_byte()..end].trim().to_owned()
                })
                .unwrap_or_default(),
            header: source[line_start(source, heading.start_byte())..header_end]
                .trim_end()
                .to_owned(),
            footer: String::new(),
            content: Content::new(source, line_start(source, heading.start_byte())..section_end),
            children: markdown_items(&headings[1..next], source, section_end),
            test_only: false,
            contains_tests: false,
            parameters: None,
        });
        headings = &headings[next..];
    }
    items
}

fn heading_level(heading: Node<'_>) -> usize {
    let mut cursor = heading.walk();
    heading
        .named_children(&mut cursor)
        .find_map(|child| match child.kind() {
            "atx_h1_marker" | "setext_h1_underline" => Some(1),
            "atx_h2_marker" | "setext_h2_underline" => Some(2),
            "atx_h3_marker" => Some(3),
            "atx_h4_marker" => Some(4),
            "atx_h5_marker" => Some(5),
            "atx_h6_marker" => Some(6),
            _ => None,
        })
        .unwrap_or(6)
}

fn text<'a>(source: &'a str, node: Node<'_>) -> &'a str {
    &source[node.byte_range()]
}

/// Whitespace that keeps `node` in the same column as in `source`, the text it was parsed from.
///
/// This is limited, as repeating it for each of many declarations on a line could use too much memory.
fn indentation(source: &str, node: Node<'_>) -> String {
    const MAX_WIDTH: usize = 256;
    let prefix = &source[node.start_byte() - node.start_position().column..node.start_byte()];
    prefix
        .chars()
        .map(|c| if c.is_whitespace() { c } else { ' ' })
        .take(MAX_WIDTH)
        .collect()
}

fn line_start(source: &str, byte: usize) -> usize {
    source[..byte].rfind('\n').map_or(0, |newline| newline + 1)
}

fn indented(source: &str, node: Node<'_>, range: Range<usize>) -> String {
    format!("{}{}", indentation(source, node), sanitized(source, node, range))
}

fn sanitized(source: &str, node: Node<'_>, range: Range<usize>) -> String {
    let mut replacements = Vec::new();
    redactions(node, &range, &mut replacements);
    let mut output = String::new();
    let mut start = range.start;
    for (hidden, replacement) in replacements {
        output.push_str(&source[start..hidden.start]);
        output.push_str(replacement);
        start = hidden.end;
    }
    output.push_str(&source[start..range.end]);
    output
}

fn redactions(node: Node<'_>, visible: &Range<usize>, out: &mut Vec<(Range<usize>, &'static str)>) {
    if node.end_byte() <= visible.start || node.start_byte() >= visible.end {
        return;
    }
    let replacement = match node.kind() {
        "block" => Some("{ … }"),
        "closure_expression" | "lambda" => Some("…"),
        "token_tree" | "token_tree_pattern" => Some(match node.child(0).map(|child| child.kind()) {
            Some("(") => "(…)",
            Some("[") => "[…]",
            _ => "{ … }",
        }),
        "line_comment" | "block_comment" | "comment" => Some(""),
        _ => None,
    };
    if let Some(replacement) = replacement {
        if node.start_byte() >= visible.start && node.end_byte() <= visible.end {
            out.push((node.byte_range(), replacement));
        }
        return;
    }
    let value = matches!(node.kind(), "const_item" | "static_item" | "enum_variant" | "attribute")
        .then(|| node.child_by_field_name("value"))
        .flatten();
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if Some(child) == value && child.start_byte() >= visible.start && child.end_byte() <= visible.end {
            out.push((child.byte_range(), "…"));
        } else {
            redactions(child, visible, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Language, parse};

    #[test]
    fn deeply_nested_markdown_does_not_crash() -> gix_testtools::TestResult {
        // `tree-sitter-md` 0.5.3 overflowed a buffer with 255 open blocks, aborting the process.
        let source = "> ".repeat(255) + "text\n";
        let items = parse(&source, Language::Markdown)?;
        assert_eq!(items.len(), 1, "without headings, there is only the document itself");
        assert_eq!(&*items[0].content, source, "the document keeps all of its content");
        Ok(())
    }

    #[test]
    fn mixed_markdown_headings_share_a_hierarchy() -> gix_testtools::TestResult {
        let items = parse(
            "Preamble

Guide
=====

Details
-------

### Nested

Hidden prose

# Next
",
            Language::Markdown,
        )?;
        assert_eq!(items.len(), 3, "the preamble and top-level headings are siblings");
        let guide = &items[1];
        assert_eq!(guide.header, "Guide\n=====", "setext formatting is retained");
        assert_eq!(guide.children.len(), 1, "the level-two heading belongs to the guide");
        assert_eq!(guide.children[0].name, "Details");
        assert_eq!(guide.children[0].children[0].header, "### Nested");
        assert!(
            guide.children[0].children[0].content.contains("Hidden prose"),
            "prose participates in comparison without appearing in the header"
        );
        Ok(())
    }

    #[test]
    fn markdown_headings_keep_container_markers_without_next_line_continuations() -> gix_testtools::TestResult {
        for (source, header, name) in [
            (
                "> # Quoted
> secret_prose
",
                "> # Quoted",
                "Quoted",
            ),
            (
                "- # Listed

  secret_prose
",
                "- # Listed",
                "Listed",
            ),
            (
                "> Guide
> =====
> secret_prose
",
                "> Guide
> =====",
                "Guide",
            ),
        ] {
            let items = parse(source, Language::Markdown)?;
            assert_eq!(
                items.len(),
                1,
                "container markers are part of the heading, not a preamble"
            );
            assert_eq!(items[0].header, header, "only the source heading lines are displayed");
            assert_eq!(
                items[0].name, name,
                "next-line continuation markers aren't part of the title"
            );
        }
        Ok(())
    }

    #[test]
    fn closing_braces_retain_source_indentation_unless_inline() -> gix_testtools::TestResult {
        let items = parse(
            "mod odd {
    fn hidden() { secret(); }
  }
",
            Language::Rust,
        )?;
        assert_eq!(
            items[0].footer, "  }",
            "a multiline closing brace retains its original indentation"
        );
        let items = parse("mod inline { fn hidden() { secret(); } }", Language::Rust)?;
        assert_eq!(
            items[0].footer, "}",
            "an inline closing brace aligns with its container"
        );
        Ok(())
    }

    #[test]
    fn deep_nesting_does_not_overflow_the_stack() -> gix_testtools::TestResult {
        let modules = |depth| "mod a { ".repeat(depth) + &"} ".repeat(depth);
        let tuples = |depth| format!("type T = {}u8{};", "(".repeat(depth), ",)".repeat(depth));
        let cfgs = |depth| format!("#[cfg({}test{})] fn f() {{}}", "all(".repeat(depth), ")".repeat(depth));
        let methods = |depth| {
            format!(
                "class A:\n def f(a={}1{}): pass\n",
                "(".repeat(depth),
                ",)".repeat(depth)
            )
        };
        for (nested, language) in [
            (&modules as &dyn Fn(usize) -> String, Language::Rust),
            (&tuples, Language::Rust),
            (&cfgs, Language::Rust),
            (&methods, Language::Python),
        ] {
            assert_eq!(
                parse(&nested(100), language)?.len(),
                1,
                "moderate nesting is still outlined"
            );
            let err = parse(&nested(10_000), language).expect_err("the nesting could overflow the stack");
            assert!(
                err.to_string().starts_with("Input is nested too deeply to outline"),
                "the error names the reason: {err}"
            );
        }

        let chain = format!("x{};", ".y()".repeat(10_000));
        let inner_cfg = format!("#![cfg({}test{})]", "all(".repeat(10_000), ")".repeat(10_000));
        for body in [chain, inner_cfg] {
            assert_eq!(
                parse(&format!("fn f() {{ {body} }}"), Language::Rust)?.len(),
                1,
                "nesting in hidden function bodies doesn't matter"
            );
        }
        Ok(())
    }

    #[test]
    fn deeply_indented_python_is_rejected_without_crashing() -> gix_testtools::TestResult {
        let nested = |depth: usize, indent: fn(usize) -> String, body: &str| {
            (0..depth)
                .map(|columns| indent(columns) + "if x:\n")
                .chain([indent(depth) + body + "\n"])
                .collect::<String>()
        };
        let spaces = |columns| " ".repeat(columns);
        let tabs = |columns| "\t".repeat(columns / 8) + &" ".repeat(columns % 8);
        let continued = |columns| " \\\n".repeat(columns);
        let continued_crlf = |columns| " \\\r\n".repeat(columns);
        // This backslash is part of the comment, so it doesn't continue the line.
        let after_comment = |columns| "#\\\n".to_string() + &" ".repeat(columns);
        // Open strings take up space in the scanner's buffer, so fewer levels fit.
        let interpolated = "f'{".repeat(255) + "x" + &"}'".repeat(255);

        parse(&nested(356, spaces, &interpolated), Language::Python)?;
        let wide = spaces(1000);
        let padded = format!(
            "a = '{wide}'
b = '''
{wide}'''
c = (1,
{wide}2)
"
        );
        assert_eq!(
            parse(&padded, Language::Python)?.len(),
            3,
            "a few wide runs of whitespace are harmless"
        );
        for source in [
            nested(511, tabs, "'a'"),
            nested(511, continued, "'a'"),
            nested(511, continued_crlf, "'a'"),
            nested(511, after_comment, "'a'"),
            nested(384, spaces, &interpolated),
        ] {
            let err = parse(&source, Language::Python).expect_err("the scanner could overflow its buffer");
            assert!(
                err.to_string()
                    .starts_with("Python input is indented too deeply to parse"),
                "the error names the reason: {err}"
            );
        }
        Ok(())
    }
}
