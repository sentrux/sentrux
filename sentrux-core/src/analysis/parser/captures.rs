//! Tree-sitter capture classification and processing helpers.
//!
//! Extracted from parser.rs to keep that module under 500 lines.
//! Contains the two-pass capture classification logic, entry-tag detection,
//! and per-match-kind processing (func def, class def, import, call).

use super::imports::{
    count_complexity_ast, count_cognitive_complexity_ast,
    count_parameters, hash_body,
    extract_base_classes,
    lang_uses_dot_separator, normalize_module_path,
};
use crate::core::types::{ClassInfo, FuncInfo};
use std::collections::HashSet;

/// Match classification for two-pass capture processing.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum MatchKind {
    FuncDef,
    ClassDef,
    Import,
    Call,
}

pub(super) struct CaptureResult<'a> {
    pub(super) match_type: Option<MatchKind>,
    pub(super) match_node: Option<tree_sitter::Node<'a>>,
    pub(super) name_text: Option<String>,
    pub(super) class_kind: Option<&'a str>,
    pub(super) import_module_text: Option<String>,
    pub(super) import_node: Option<tree_sitter::Node<'a>>,
    pub(super) call_line: u32,
}

/// Set the result to a class definition with the given kind.
fn set_class_def<'a>(r: &mut CaptureResult<'a>, node: tree_sitter::Node<'a>, kind: &'static str) {
    r.match_type = Some(MatchKind::ClassDef);
    r.match_node = Some(node);
    r.class_kind = Some(kind);
}

/// Process a scoped call path, extracting the module portion as an import.
fn process_scoped_path(
    node: tree_sitter::Node,
    content: &[u8],
    imports: &mut Vec<String>,
    import_set: &mut HashSet<String>,
) {
    if let Ok(path_text) = node.utf8_text(content) {
        if let Some(last_sep) = path_text.rfind("::") {
            let module_part = &path_text[..last_sep];
            // Scoped paths (Rust ::) always use false for dots, empty namespace_sep
            let normalized = normalize_module_path(module_part, false, "");
            if !normalized.is_empty() && import_set.insert(normalized.clone()) {
                imports.push(normalized);
            }
        }
    }
}

/// Handle definition and reference captures (func/class/call/name).
fn handle_definition_capture<'a>(
    cname: &str,
    cap: &tree_sitter::QueryCapture<'a>,
    content: &[u8],
    r: &mut CaptureResult<'a>,
) -> bool {
    match cname {
        "definition.function" | "definition.method" | "func.def" => {
            r.match_type = Some(MatchKind::FuncDef);
            r.match_node = Some(cap.node);
            true
        }
        "definition.class" => { set_class_def(r, cap.node, "class"); true }
        "definition.interface" => { set_class_def(r, cap.node, "interface"); true }
        "definition.adt" => { set_class_def(r, cap.node, "adt"); true }
        "definition.type" => { set_class_def(r, cap.node, "type"); true }
        "class.def" => {
            r.match_type = Some(MatchKind::ClassDef);
            r.match_node = Some(cap.node);
            if r.class_kind.is_none() { r.class_kind = Some("class"); }
            true
        }
        "reference.call" | "reference.class" | "reference.send" | "reference.type" | "call" => {
            if r.match_type.is_none() {
                r.match_type = Some(MatchKind::Call);
                r.call_line = cap.node.start_position().row as u32 + 1;
            }
            // For reference.type, the captured node IS the name (e.g., "FEMScaffold")
            if cname == "reference.type" {
                r.name_text = cap.node.utf8_text(content).ok().map(|s| s.to_string());
            }
            true
        }
        "name" | "func.name" | "class.name" | "call.name" | "mod.name" => {
            r.name_text = cap.node.utf8_text(content).ok().map(|s| s.to_string());
            true
        }
        _ => false,
    }
}

/// Handle import, scoped path, and entry-point captures.
fn handle_import_capture<'a>(
    cname: &str,
    cap: &tree_sitter::QueryCapture<'a>,
    content: &[u8],
    lang: &str,
    r: &mut CaptureResult<'a>,
    imports: &mut Vec<String>,
    import_set: &mut HashSet<String>,
    tags: &mut Vec<String>,
    tag_set: &mut HashSet<String>,
) {
    match cname {
        "import" => {
            if !is_test_mod(cap.node, content, lang) {
                r.match_type = Some(MatchKind::Import);
                r.import_node = Some(cap.node);
            }
        }
        "import.module" => {
            r.import_module_text = cap.node.utf8_text(content).ok().map(|s| {
                s.trim_matches(|c: char| c == '"' || c == '\'').to_string()
            });
        }
        "call.scoped_path" => {
            process_scoped_path(cap.node, content, imports, import_set);
        }
        "entry" | "entry.point" => {
            classify_entry_tag(cap.node, content, lang, tags, tag_set);
        }
        _ => {}
    }
}

/// Process a single capture, updating the result accordingly.
fn process_single_capture<'a>(
    cname: &str,
    cap: &tree_sitter::QueryCapture<'a>,
    content: &[u8],
    lang: &str,
    r: &mut CaptureResult<'a>,
    imports: &mut Vec<String>,
    import_set: &mut HashSet<String>,
    tags: &mut Vec<String>,
    tag_set: &mut HashSet<String>,
) {
    if handle_definition_capture(cname, cap, content, r) {
        return;
    }
    handle_import_capture(cname, cap, content, lang, r, imports, import_set, tags, tag_set);
}

pub(super) fn classify_captures<'a>(
    captures: &'a [tree_sitter::QueryCapture<'a>],
    capture_names: &[&str],
    content: &[u8],
    lang: &str,
    imports: &mut Vec<String>,
    import_set: &mut HashSet<String>,
    tags: &mut Vec<String>,
    tag_set: &mut HashSet<String>,
) -> CaptureResult<'a> {
    let mut r = CaptureResult {
        match_type: None,
        match_node: None,
        name_text: None,
        class_kind: None,
        import_module_text: None,
        import_node: None,
        call_line: 0,
    };

    for cap in captures {
        let cname = capture_names[cap.index as usize];
        process_single_capture(cname, cap, content, lang, &mut r, imports, import_set, tags, tag_set);
    }
    r
}

/// Check if an attribute node matches all test attribute patterns.
/// Generic: patterns come from plugin TOML `test_attribute_patterns`.
fn is_test_attribute(sib: tree_sitter::Node, content: &[u8], patterns: &[String]) -> bool {
    if patterns.is_empty() { return false; }
    if let Ok(text) = sib.utf8_text(content) {
        patterns.iter().all(|p| text.contains(p.as_str()))
    } else {
        false
    }
}

/// Check if a tree-sitter node is a test module declaration preceded by a test attribute.
/// Configured via test_module_kind and test_attribute_kind in plugin TOML.
/// Test modules are not production dependencies -- including them creates
/// false mutual edges that inflate upward violations.
fn is_test_mod(node: tree_sitter::Node, content: &[u8], lang: &str) -> bool {
    let profile = crate::analysis::lang_registry::profile(lang);
    let sem = &profile.semantics;
    if sem.test_module_kind.is_empty() || sem.test_attribute_kind.is_empty() {
        return false;
    }
    if node.kind() != sem.test_module_kind {
        return false;
    }
    let mut sibling = node.prev_sibling();
    while let Some(sib) = sibling {
        if sib.kind() != sem.test_attribute_kind {
            break;
        }
        if is_test_attribute(sib, content, &sem.test_attribute_patterns) {
            return true;
        }
        sibling = sib.prev_sibling();
    }
    false
}

/// Map an entry-point tag line to its canonical label.
/// Checks against entry_point_patterns from the language's plugin TOML.
/// Falls back to a universal "@main" label if any configured pattern matches.
fn entry_tag_label(tag: &str, lang: &str) -> Option<String> {
    let profile = crate::analysis::lang_registry::profile(lang);
    let patterns = &profile.semantics.entry_point_patterns;
    if patterns.is_empty() {
        return None;
    }
    for pattern in patterns {
        if tag.contains(pattern.as_str()) {
            // Use pattern as label, or "@main" for common patterns
            if pattern.contains("main") {
                return Some("@main".to_string());
            }
            return Some(pattern.clone());
        }
    }
    None
}

fn classify_entry_tag(
    node: tree_sitter::Node,
    content: &[u8],
    lang: &str,
    tags: &mut Vec<String>,
    tag_set: &mut HashSet<String>,
) {
    let text = match node.utf8_text(content) {
        Ok(t) => t,
        Err(_) => return,
    };
    let tag = text.lines().next().unwrap_or(text).trim();
    if let Some(label) = entry_tag_label(tag, lang) {
        if tag_set.insert(label.clone()) {
            tags.push(label);
        }
    }
}

/// Shared context for parsing a single file — bundles the file content and
/// language that every process_func_def / process_class_def call needs.
pub(super) struct ParseContext<'a> {
    pub content: &'a [u8],
    pub lang: &'a str,
}

/// Compute cyclomatic + cognitive complexity for a function node.
fn compute_complexity(
    node: tree_sitter::Node,
    content: &[u8],
    profile: &crate::analysis::plugin::profile::LanguageProfile,
) -> (u32, u32) {
    if profile.semantics.complexity.is_configured() {
        let cc = count_complexity_ast(node, content, profile);
        let cog = count_cognitive_complexity_ast(node, content, profile);
        (cc, cog)
    } else {
        (1u32, 0u32)
    }
}

/// Detect whether a function is public via keyword prefix or method-parent-kind ancestry.
fn detect_visibility(
    node: tree_sitter::Node,
    body: &str,
    profile: &crate::analysis::plugin::profile::LanguageProfile,
) -> bool {
    let keywords = &profile.semantics.public_keywords;
    let mut is_public = if keywords.is_empty() {
        false
    } else {
        let text = body.trim_start();
        keywords.iter().any(|kw: &String| text.starts_with(kw.as_str()))
    };
    if !is_public && !profile.semantics.method_parent_kinds.is_empty() {
        let mut ancestor = node.parent();
        while let Some(parent) = ancestor {
            if profile.semantics.method_parent_kinds.iter()
                .any(|k| k == parent.kind()) {
                is_public = true;
                break;
            }
            ancestor = parent.parent();
        }
    }
    is_public
}

/// Detect whether a function has test decorators (body text or preceding sibling).
fn detect_is_test(
    node: tree_sitter::Node,
    body: &str,
    content: &[u8],
    profile: &crate::analysis::plugin::profile::LanguageProfile,
) -> bool {
    if profile.semantics.test_decorators.is_empty() {
        return false;
    }
    let mut found = profile.semantics.test_decorators.iter()
        .any(|d: &String| body.contains(d.as_str()));
    if !found {
        if let Some(prev) = node.prev_sibling() {
            if let Ok(prev_text) = prev.utf8_text(content) {
                found = profile.semantics.test_decorators.iter()
                    .any(|d: &String| prev_text.contains(d.as_str()));
            }
        }
    }
    found
}

pub(super) fn process_func_def(
    name: String,
    match_node: Option<tree_sitter::Node>,
    fallback_node: tree_sitter::Node,
    pctx: &ParseContext<'_>,
    functions: &mut Vec<FuncInfo>,
    func_set: &mut HashSet<(String, u32)>,
) {
    let node = match_node.unwrap_or(fallback_node);
    // tree-sitter-dart puts a function's signature and body in sibling
    // nodes (`function_signature` and `function_body`) instead of wrapping
    // both in one definition node. The tags query captures the signature,
    // so include the following body when one is present.
    let dart_body = if pctx.lang == "dart" {
        dart_function_body(node)
    } else {
        None
    };
    let sl = node.start_position().row as u32 + 1;
    if func_set.insert((name.clone(), sl)) {
        let el = dart_body
            .map(|body| body.end_position().row as u32 + 1)
            .unwrap_or_else(|| node.end_position().row as u32 + 1);
        let ln = el - sl + 1;
        let body = dart_body
            .and_then(|body| {
                std::str::from_utf8(&pctx.content[node.start_byte()..body.end_byte()]).ok()
            })
            .or_else(|| node.utf8_text(pctx.content).ok())
            .unwrap_or("");
        let profile = crate::analysis::lang_registry::profile(pctx.lang);
        let (cc, cog) = match dart_body {
            Some(body_node) => {
                let (sig_cc, sig_cog) = compute_complexity(node, pctx.content, profile);
                let (body_cc, body_cog) = compute_complexity(body_node, pctx.content, profile);
                (
                    sig_cc.saturating_add(body_cc).saturating_sub(1),
                    sig_cog.saturating_add(body_cog),
                )
            }
            None => compute_complexity(node, pctx.content, profile),
        };
        let pc = count_parameters(node, pctx.content, pctx.lang);
        let bh = hash_body(body, pctx.lang);
        let is_public = detect_visibility(node, body, profile);
        let is_test = detect_is_test(node, body, pctx.content, profile);
        functions.push(FuncInfo {
            n: name, sl, el, ln,
            cc: Some(cc),
            cog: Some(cog),
            pc: Some(pc),
            bh: if bh != 0 { Some(bh) } else { None },
            d: None, co: None,
            is_public: is_public || is_test,
            is_method: false,
        });
    }
}

/// Find the sibling `function_body` that completes a Dart function signature.
fn dart_function_body<'a>(node: tree_sitter::Node<'a>) -> Option<tree_sitter::Node<'a>> {
    let mut anchor = node;
    while let Some(parent) = anchor.parent() {
        if matches!(parent.kind(), "method_signature" | "declaration") {
            anchor = parent;
        } else {
            break;
        }
    }
    let next = anchor.next_named_sibling()?;
    (next.kind() == "function_body").then_some(next)
}

pub(super) fn process_class_def(
    name_text: Option<String>,
    match_node: Option<tree_sitter::Node>,
    class_kind: Option<&str>,
    pctx: &ParseContext<'_>,
    classes: &mut Vec<ClassInfo>,
) {
    let name = name_text.unwrap_or_else(|| {
        match_node.map(|n| n.kind().to_string()).unwrap_or_default()
    });
    if !name.is_empty() {
        let bases = match_node.and_then(|node| extract_base_classes(node, pctx.content, pctx.lang));
        classes.push(ClassInfo {
            n: name, m: None, b: bases,
            k: class_kind.map(|s| s.to_string()),
        });
    }
}

/// Apply module name transform from plugin profile (e.g., Elixir PascalCase→snake_case).
fn apply_module_transform(module: &str, transform: &str) -> String {
    match transform {
        "pascal_to_snake" => super::lang_extractors::pascal_to_snake_path(module),
        _ => module.to_string(),
    }
}

/// Insert a normalized module path into imports if non-empty and not seen.
fn insert_normalized(raw: &str, dots_are_seps: bool, namespace_sep: &str, imports: &mut Vec<String>, import_set: &mut HashSet<String>) {
    let module = normalize_module_path(raw, dots_are_seps, namespace_sep);
    if !module.is_empty() && import_set.insert(module.clone()) {
        imports.push(module);
    }
}

/// Context for processing a single import match — groups the captured fields
/// from classify_captures that are forwarded to process_import.
pub(super) struct ImportContext<'a> {
    pub import_module_text: Option<String>,
    pub name_text: Option<String>,
    pub import_node: Option<tree_sitter::Node<'a>>,
    pub match_node: Option<tree_sitter::Node<'a>>,
}

/// Try brace expansion and AST-based extraction from an import node.
fn resolve_import_from_node(
    node: tree_sitter::Node,
    content: &[u8],
    profile: &crate::analysis::plugin::profile::LanguageProfile,
    transform: &str,
    dots_are_seps: bool,
    namespace_sep: &str,
    imports: &mut Vec<String>,
    import_set: &mut HashSet<String>,
) {
    let strategy = &profile.semantics.import_ast.strategy;
    if strategy != "scoped_path" {
        if let Ok(text) = node.utf8_text(content) {
            let expanded = super::imports::expand_braces(text);
            if !expanded.is_empty() {
                for raw in &expanded {
                    let module = apply_module_transform(raw, transform);
                    insert_normalized(&module, dots_are_seps, namespace_sep, imports, import_set);
                }
                return;
            }
        }
    }
    if profile.semantics.import_ast.is_configured() {
        let paths = super::ast_import_walker::extract_imports_from_ast(
            node, content, &profile.semantics.import_ast,
        );
        for raw in paths {
            insert_normalized(&raw, dots_are_seps, namespace_sep, imports, import_set);
        }
    }
}

pub(super) fn process_import(
    ictx: &ImportContext<'_>,
    lang: &str,
    content: &[u8],
    imports: &mut Vec<String>,
    import_set: &mut HashSet<String>,
) {
    let profile = crate::analysis::lang_registry::profile(lang);
    let dots_are_seps = lang_uses_dot_separator(lang);
    let namespace_sep = profile.semantics.resolver.namespace_separator.as_str();
    let transform = &profile.semantics.import_ast.module_name_transform;
    if let Some(module) = &ictx.import_module_text {
        let module = apply_module_transform(module, transform);
        insert_normalized(&module, dots_are_seps, namespace_sep, imports, import_set);
    } else if let Some(module) = &ictx.name_text {
        let module = apply_module_transform(module, transform);
        insert_normalized(&module, dots_are_seps, namespace_sep, imports, import_set);
    } else if let Some(node) = ictx.import_node.or(ictx.match_node) {
        resolve_import_from_node(node, content, profile, transform, dots_are_seps, namespace_sep, imports, import_set);
    }
}
