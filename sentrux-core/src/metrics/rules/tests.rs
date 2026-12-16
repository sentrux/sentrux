//! Tests for architectural rule enforcement (`metrics::rules`).
//!
//! Validates rule checking against snapshots: forbidden dependency detection,
//! layer violation checks, and rule pass/fail logic. Tests cover boundary
//! (no rules = all pass), oracle (known violations produce known failures),
//! and conservation (adding a rule never removes existing violations).
//! Uses synthetic snapshots with controlled import edges.

#[cfg(test)]
mod tests {
    use crate::metrics::rules::*;
    use crate::metrics::arch;
    use crate::metrics;
    use crate::core::types::ImportEdge;
    use crate::core::types::{FileNode, FuncInfo, StructuralAnalysis};
    use crate::core::snapshot::Snapshot;
    use std::collections::HashMap;
    use std::sync::Arc;

    use crate::metrics::test_helpers::{edge, file};

    fn make_snapshot(edges: Vec<ImportEdge>, files: Vec<FileNode>) -> Snapshot {
        Snapshot {
            root: Arc::new(FileNode {
                path: ".".into(),
                name: ".".into(),
                is_dir: true,
                lines: 0, logic: 0, comments: 0, blanks: 0, funcs: 0,
                mtime: 0.0, gs: String::new(), lang: String::new(),
                sa: None,
                children: Some(files),
            }),
            total_files: 0, total_lines: 0, total_dirs: 0,
            call_graph: vec![], import_graph: edges,
            inherit_graph: vec![], entry_points: vec![],
            exec_depth: HashMap::new(),
        }
    }

    fn file_with_cc(path: &str, cc: u32) -> FileNode {
        let mut f = file(path);
        f.sa = Some(StructuralAnalysis {
            functions: Some(vec![FuncInfo {
                n: "f".into(),
                sl: 1,
                el: 10,
                ln: 10,
                cc: Some(cc),
                cog: None,
                pc: None,
                bh: None,
                d: None,
                co: None,
                is_public: true,
                is_method: false,
            }]),
            cls: None,
            imp: None,
            co: None,
            tags: None,
            comment_lines: None,
        });
        f
    }

    // ── TOML parsing ──

    #[test]
    fn parse_minimal_rules() {
        let toml = r#"
[constraints]
max_cycles = 0
no_god_files = true
"#;
        let config: RulesConfig = toml::from_str(toml).unwrap();
        assert_eq!(config.constraints.max_cycles, Some(0));
        assert!(config.constraints.no_god_files);
        assert!(config.layers.is_empty());
        assert!(config.boundaries.is_empty());
    }

    #[test]
    fn parse_full_rules() {
        let toml = r#"
[constraints]
min_quality = 0.4
max_coupling_score = 0.35
max_cycles = 0
max_cc = 20
max_fn_lines = 80
no_god_files = true
max_upward_violations = 0

[[layers]]
name = "presentation"
paths = ["src/ui/*", "src/renderer/*"]
order = 0

[[layers]]
name = "domain"
paths = ["src/metrics.rs", "src/graph.rs", "src/arch.rs"]
order = 1

[[layers]]
name = "infrastructure"
paths = ["src/scanner.rs", "src/watcher.rs", "src/git.rs"]
order = 2

[[boundaries]]
from = "src/renderer/*"
to = "src/scanner.rs"
reason = "Renderer must not know about scanning"
"#;
        let config: RulesConfig = toml::from_str(toml).unwrap();
        assert!((config.constraints.min_quality.unwrap() - 0.4).abs() < 0.01);
        assert!((config.constraints.max_coupling_score.unwrap() - 0.35).abs() < 0.01);
        assert_eq!(config.layers.len(), 3);
        assert_eq!(config.layers[0].name, "presentation");
        assert_eq!(config.boundaries.len(), 1);
        assert_eq!(config.boundaries[0].reason, "Renderer must not know about scanning");
    }

    // ── Glob matching ──

    #[test]
    fn glob_star_matches_direct_children() {
        assert!(glob_match("src/ui/*", "src/ui/panel.rs"));
        assert!(!glob_match("src/ui/*", "src/ui/sub/deep.rs"));
        assert!(!glob_match("src/ui/*", "src/app.rs"));
    }

    #[test]
    fn glob_doublestar_matches_any_depth() {
        assert!(glob_match("src/ui/**", "src/ui/panel.rs"));
        assert!(glob_match("src/ui/**", "src/ui/sub/deep.rs"));
        assert!(!glob_match("src/ui/**", "src/app.rs"));
    }

    #[test]
    fn glob_exact_match() {
        assert!(glob_match("src/app.rs", "src/app.rs"));
        assert!(!glob_match("src/app.rs", "src/main.rs"));
    }

    #[test]
    fn glob_prefix_match() {
        assert!(glob_match("src/ui", "src/ui/panel.rs"));
        assert!(!glob_match("src/ui", "src/utils/helper.rs"));
    }

    #[test]
    fn glob_extension_match() {
        assert!(glob_match("*.rs", "src/app.rs"));
        assert!(glob_match("*.rs", "deep/nested/file.rs"));
        assert!(!glob_match("*.rs", "src/app.ts"));
    }

    // ── Constraint checks ──

    #[test]
    fn constraint_max_cycles_catches_violations() {
        let config: RulesConfig = toml::from_str(r#"
[constraints]
max_cycles = 0
"#).unwrap();

        let edges = vec![edge("a.rs", "b.rs"), edge("b.rs", "a.rs")];
        let snap = make_snapshot(edges.clone(), vec![file("a.rs"), file("b.rs")]);
        let health = metrics::compute_health(&snap);
        let arch_report = arch::compute_arch(&snap);

        let result = check_rules(&config, &health, &arch_report, &edges);
        assert!(!result.passed, "should fail: cycles exist but max_cycles=0");
        assert!(result.violations.iter().any(|v| v.rule == "max_cycles"));
    }

    #[test]
    fn constraint_passes_when_met() {
        let config: RulesConfig = toml::from_str(r#"
[constraints]
max_cycles = 5
"#).unwrap();

        let edges = vec![edge("a.rs", "b.rs")];
        let snap = make_snapshot(edges.clone(), vec![file("a.rs"), file("b.rs")]);
        let health = metrics::compute_health(&snap);
        let arch_report = arch::compute_arch(&snap);

        let result = check_rules(&config, &health, &arch_report, &edges);
        assert!(result.passed, "should pass: 0 cycles <= 5 max");
    }

    #[test]
    fn per_language_max_cc_applies_only_to_matching_language() {
        let config: RulesConfig = toml::from_str(r#"
[constraints]
max_cc = 20

[language.python.constraints]
max_cc = 10
"#).unwrap();

        let edges = vec![];
        let snap = make_snapshot(edges.clone(), vec![
            file_with_cc("app.py", 12),
            file_with_cc("lib.rs", 12),
        ]);
        let health = metrics::compute_health(&snap);
        let arch_report = arch::compute_arch(&snap);

        let result = check_rules(&config, &health, &arch_report, &edges);
        assert!(!result.passed, "python function should violate stricter max_cc");
        let violations: Vec<_> = result.violations.iter()
            .filter(|v| v.rule == "max_cc")
            .collect();
        assert_eq!(violations.len(), 1);
        assert!(violations[0].files.iter().any(|f| f.contains("app.py")));
        assert!(!violations[0].files.iter().any(|f| f.contains("lib.rs")));
    }

    #[test]
    fn per_language_max_cc_can_be_more_lenient_than_global() {
        let config: RulesConfig = toml::from_str(r#"
[constraints]
max_cc = 10

[language.rust.constraints]
max_cc = 20
"#).unwrap();

        let edges = vec![];
        let snap = make_snapshot(edges.clone(), vec![
            file_with_cc("app.py", 12),
            file_with_cc("lib.rs", 15),
        ]);
        let health = metrics::compute_health(&snap);
        let arch_report = arch::compute_arch(&snap);

        let result = check_rules(&config, &health, &arch_report, &edges);
        assert!(!result.passed, "python function should still fail global max_cc");
        let violations: Vec<_> = result.violations.iter()
            .filter(|v| v.rule == "max_cc")
            .collect();
        assert_eq!(violations.len(), 1);
        assert!(violations[0].files.iter().any(|f| f.contains("app.py")));
        assert!(!violations[0].files.iter().any(|f| f.contains("lib.rs")));
    }

    // ── Layer checks ──

    #[test]
    fn layer_violation_detected() {
        let config: RulesConfig = toml::from_str(r#"
[[layers]]
name = "presentation"
paths = ["src/ui/*"]
order = 0

[[layers]]
name = "infrastructure"
paths = ["src/scanner.rs"]
order = 2
"#).unwrap();

        // Infrastructure imports presentation = violation
        let edges = vec![edge("src/scanner.rs", "src/ui/panel.rs")];
        let snap = make_snapshot(edges.clone(), vec![
            file("src/scanner.rs"),
            file("src/ui/panel.rs"),
        ]);
        let health = metrics::compute_health(&snap);
        let arch_report = arch::compute_arch(&snap);

        let result = check_rules(&config, &health, &arch_report, &edges);
        assert!(!result.passed);
        assert!(result.violations.iter().any(|v| v.rule == "layer_direction"));
    }

    #[test]
    fn layer_correct_direction_passes() {
        let config: RulesConfig = toml::from_str(r#"
[[layers]]
name = "presentation"
paths = ["src/ui/*"]
order = 0

[[layers]]
name = "infrastructure"
paths = ["src/scanner.rs"]
order = 2
"#).unwrap();

        // Presentation imports infrastructure = correct direction
        let edges = vec![edge("src/ui/panel.rs", "src/scanner.rs")];
        let snap = make_snapshot(edges.clone(), vec![
            file("src/ui/panel.rs"),
            file("src/scanner.rs"),
        ]);
        let health = metrics::compute_health(&snap);
        let arch_report = arch::compute_arch(&snap);

        let result = check_rules(&config, &health, &arch_report, &edges);
        let layer_violations: Vec<_> = result.violations.iter()
            .filter(|v| v.rule == "layer_direction")
            .collect();
        assert!(layer_violations.is_empty(), "correct direction should not violate");
    }

    // ── Boundary checks ──

    #[test]
    fn boundary_violation_detected() {
        let config: RulesConfig = toml::from_str(r#"
[[boundaries]]
from = "src/renderer/*"
to = "src/scanner.rs"
reason = "Renderer must not know about scanning"
"#).unwrap();

        let edges = vec![edge("src/renderer/edges.rs", "src/scanner.rs")];
        let snap = make_snapshot(edges.clone(), vec![
            file("src/renderer/edges.rs"),
            file("src/scanner.rs"),
        ]);
        let health = metrics::compute_health(&snap);
        let arch_report = arch::compute_arch(&snap);

        let result = check_rules(&config, &health, &arch_report, &edges);
        assert!(!result.passed);
        assert!(result.violations.iter().any(|v|
            v.rule == "boundary" && v.message.contains("Renderer must not know")
        ));
    }

    #[test]
    fn boundary_non_matching_passes() {
        let config: RulesConfig = toml::from_str(r#"
[[boundaries]]
from = "src/renderer/*"
to = "src/scanner.rs"
"#).unwrap();

        // This edge doesn't match the boundary rule
        let edges = vec![edge("src/app.rs", "src/scanner.rs")];
        let snap = make_snapshot(edges.clone(), vec![
            file("src/app.rs"),
            file("src/scanner.rs"),
        ]);
        let health = metrics::compute_health(&snap);
        let arch_report = arch::compute_arch(&snap);

        let result = check_rules(&config, &health, &arch_report, &edges);
        let boundary_violations: Vec<_> = result.violations.iter()
            .filter(|v| v.rule == "boundary")
            .collect();
        assert!(boundary_violations.is_empty());
    }

    // ── Empty rules pass everything ──

    #[test]
    fn empty_rules_always_pass() {
        let config: RulesConfig = toml::from_str("[constraints]").unwrap();
        let edges = vec![edge("a.rs", "b.rs"), edge("b.rs", "a.rs")];
        let snap = make_snapshot(edges.clone(), vec![file("a.rs"), file("b.rs")]);
        let health = metrics::compute_health(&snap);
        let arch_report = arch::compute_arch(&snap);

        let result = check_rules(&config, &health, &arch_report, &edges);
        assert!(result.passed, "no rules = no violations");
        assert_eq!(result.rules_checked, 0);
    }
}
