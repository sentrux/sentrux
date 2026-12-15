//! Language plugin system — runtime-loaded tree-sitter grammars.
//!
//! Plugins live in ~/.sentrux/plugins/<lang>/ and follow the Sentrux Plugin Spec:
//! - plugin.toml (manifest with metadata, capabilities, checksums)
//! - grammars/<platform>.so|.dylib (compiled tree-sitter grammar)
//! - queries/tags.scm (tree-sitter queries for structural extraction)
//!
//! Plugins are loaded at startup and registered alongside built-in languages.
//! Plugin languages take priority over built-in (allows user overrides).

pub mod embedded;
pub mod loader;
pub mod manifest;
pub mod profile;

pub use loader::{LoadedPlugin, PluginLoadError, load_all_plugins, plugins_dir};
pub use manifest::PluginManifest;
pub use profile::{LanguageProfile, LanguageSemantics, LanguageThresholds, ComplexityNodes, ProjectConfig, ResolverConfig, DEFAULT_PROFILE};

/// Silently sync embedded plugin configs to ~/.sentrux/plugins/ at startup.
/// Overwrites plugin.toml and tags.scm if the binary version is newer.
/// Preserves grammar .dylib files (expensive, platform-specific).
/// Users never need to think about plugin versions.
pub fn sync_embedded_plugins() {
    let dir = match plugins_dir() {
        Some(d) => d,
        None => return,
    };

    for &(name, toml_content, scm_content) in embedded::EMBEDDED_PLUGINS {
        let plugin_dir = dir.join(name);
        let toml_path = plugin_dir.join("plugin.toml");
        let scm_dir = plugin_dir.join("queries");
        let scm_path = scm_dir.join("tags.scm");

        // Check if config needs update: compare CONTENT, not just version.
        // This handles: grammar tarballs overwriting with old configs,
        // user corruption, any mismatch between embedded and installed.
        let needs_update = if toml_path.exists() {
            let installed = std::fs::read_to_string(&toml_path).unwrap_or_default();
            installed.trim() != toml_content.trim()
        } else {
            true
        };
        let scm_needs_update = if scm_path.exists() && !scm_content.is_empty() {
            let installed_scm = std::fs::read_to_string(&scm_path).unwrap_or_default();
            installed_scm.trim() != scm_content.trim()
        } else {
            !scm_content.is_empty()
        };

        if !needs_update && !scm_needs_update {
            continue;
        }

        // Create directories
        let _ = std::fs::create_dir_all(&plugin_dir);
        let _ = std::fs::create_dir_all(&scm_dir);
        let _ = std::fs::create_dir_all(plugin_dir.join("grammars"));

        // Write plugin.toml and tags.scm — preserve grammar .dylib
        if needs_update {
            let _ = std::fs::write(&toml_path, toml_content);
        }
        if scm_needs_update && !scm_content.is_empty() {
            let _ = std::fs::write(&scm_path, scm_content);
        }
    }
}

/// Acquire an exclusive advisory lock for plugin directory mutations.
/// Hold the returned file for as long as writes are in progress.
pub fn lock_plugin_dir() -> Option<std::fs::File> {
    let dir = plugins_dir()?;
    lock_plugin_dir_at(&dir)
}

fn lock_plugin_dir_at(dir: &std::path::Path) -> Option<std::fs::File> {
    let _ = std::fs::create_dir_all(dir);
    let lock_file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .open(dir.join(".sync.lock"))
        .ok()?;
    if lock_file.lock().is_err() {
        return None;
    }
    Some(lock_file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lock_plugin_dir_creates_and_holds_lock_file() {
        let dir = std::env::temp_dir().join(format!("sentrux_lock_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let guard = lock_plugin_dir_at(&dir).expect("plugin lock should be acquired");
        assert!(dir.join(".sync.lock").is_file());
        drop(guard);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
