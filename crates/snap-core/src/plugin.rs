//! Plugin manifests: JSON files that describe extra commands.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::script::{Argument, Script};

/// A plugin's `plugin.json` manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginManifest {
    /// Plugin display name.
    pub name: String,
    /// One-line description shown in settings.
    pub description: String,
    /// Manifest version string, empty when omitted.
    pub version: String,
    /// Optional URL that serves manifest updates.
    pub update_url: Option<String>,
    /// Permissions the plugin declares it needs.
    pub permissions: Vec<String>,
    /// Commands the plugin offers.
    pub commands: Vec<PluginCommand>,
}

/// One command declared by a plugin.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginCommand {
    /// Searchable title.
    pub name: String,
    /// Script path, relative to the plugin folder unless absolute.
    pub path: String,
    /// Arguments asked for before running.
    pub arguments: Vec<Argument>,
    /// Extra search terms.
    pub keywords: Vec<String>,
    /// Optional icon name or path.
    pub icon: Option<String>,
    /// Whether the script's output is shown.
    pub output: bool,
    /// Whether finishing the command shows a notification.
    pub notify: bool,
    /// Whether the script runs in the background.
    pub background: bool,
    /// Optional working directory, relative to the plugin folder unless absolute.
    pub working_dir: Option<String>,
    /// Extra environment variables.
    pub environment: BTreeMap<String, String>,
    /// Optional time limit in seconds.
    pub timeout_seconds: Option<u64>,
}

/// Parse a plugin manifest, refusing one without a name or commands.
pub fn parse_manifest(bytes: &[u8]) -> Option<PluginManifest> {
    let manifest: PluginManifest = serde_json::from_slice(bytes).ok()?;
    if manifest.name.trim().is_empty() || manifest.commands.is_empty() {
        return None;
    }
    Some(manifest)
}

fn resolve(base_dir: &Path, path: &Path) -> PathBuf {
    if path.is_absolute() {
        path.to_path_buf()
    } else {
        base_dir.join(path)
    }
}

impl PluginManifest {
    /// Build the runnable scripts for this plugin, resolving relative paths
    /// against `base_dir`.
    pub fn scripts(&self, base_dir: &Path) -> Vec<Script> {
        self.commands
            .iter()
            .map(|command| Script {
                path: resolve(base_dir, Path::new(&command.path)),
                title: command.name.clone(),
                arguments: command.arguments.clone(),
                keywords: command.keywords.clone(),
                icon: command.icon.clone(),
                output: command.output,
                notify: command.notify,
                background: command.background,
                working_dir: command
                    .working_dir
                    .as_deref()
                    .map(|dir| resolve(base_dir, Path::new(dir))),
                environment: command
                    .environment
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                    .collect(),
                timeout_seconds: command.timeout_seconds,
                plugin: Some(self.name.clone()),
                ..Script::default()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manifest_parses_and_refuses_empty_name_or_commands() {
        let manifest = parse_manifest(
            br#"{
                "name": "Tools",
                "description": "Extra commands",
                "version": "1.2.0",
                "update_url": "https://example.com/tools.json",
                "permissions": ["notifications", "clipboard"],
                "commands": [{
                    "name": "Build",
                    "path": "scripts/build.ps1",
                    "arguments": [{"placeholder": "Target", "optional": true, "type": "file"}],
                    "keywords": ["compile"],
                    "icon": "hammer",
                    "output": true,
                    "notify": true,
                    "background": false,
                    "working_dir": "src",
                    "environment": {"MODE": "release"},
                    "timeout_seconds": 60
                }]
            }"#,
        )
        .unwrap();
        assert_eq!(manifest.name, "Tools");
        assert_eq!(manifest.description, "Extra commands");
        assert_eq!(manifest.version, "1.2.0");
        assert_eq!(
            manifest.update_url.as_deref(),
            Some("https://example.com/tools.json")
        );
        assert_eq!(manifest.permissions, vec!["notifications", "clipboard"]);
        assert_eq!(manifest.commands.len(), 1);
        let command = &manifest.commands[0];
        assert_eq!(command.name, "Build");
        assert_eq!(command.path, "scripts/build.ps1");
        assert_eq!(
            command.arguments,
            vec![Argument {
                placeholder: "Target".to_owned(),
                optional: true,
                kind: crate::script::ArgumentKind::File,
                ..Argument::default()
            }]
        );
        assert_eq!(command.keywords, vec!["compile"]);
        assert_eq!(command.icon.as_deref(), Some("hammer"));
        assert!(command.output);
        assert!(command.notify);
        assert!(!command.background);
        assert_eq!(command.working_dir.as_deref(), Some("src"));
        assert_eq!(command.timeout_seconds, Some(60));
        assert_eq!(
            command.environment.get("MODE").map(String::as_str),
            Some("release")
        );

        assert!(
            parse_manifest(br#"{"name":" ","commands":[{"name":"A","path":"a.ps1"}]}"#).is_none()
        );
        assert!(parse_manifest(br#"{"name":"Tools","commands":[]}"#).is_none());
        assert!(parse_manifest(b"not json").is_none());
        let minimal =
            parse_manifest(br#"{"name":"Old","commands":[{"name":"A","path":"a.ps1"}]}"#).unwrap();
        assert_eq!(minimal.version, "");
        assert_eq!(minimal.update_url, None);
        assert!(minimal.permissions.is_empty());
        assert!(!minimal.commands[0].notify);
    }

    #[test]
    fn scripts_resolve_paths_and_carry_metadata() {
        let base = std::env::temp_dir().join("snap-plugin-tools");
        let absolute_path = std::env::temp_dir().join("run.exe");
        let absolute_dir = std::env::temp_dir().join("elsewhere");
        let manifest = PluginManifest {
            name: "Tools".to_owned(),
            description: "Extra commands".to_owned(),
            version: "1.0.0".to_owned(),
            update_url: None,
            permissions: Vec::new(),
            commands: vec![
                PluginCommand {
                    name: "Build".to_owned(),
                    path: "scripts/build.ps1".to_owned(),
                    arguments: vec![Argument {
                        placeholder: "Target".to_owned(),
                        optional: true,
                        ..Argument::default()
                    }],
                    keywords: vec!["compile".to_owned()],
                    icon: Some("hammer".to_owned()),
                    output: true,
                    notify: true,
                    background: true,
                    working_dir: Some("src".to_owned()),
                    environment: BTreeMap::from([("MODE".to_owned(), "release".to_owned())]),
                    timeout_seconds: Some(60),
                },
                PluginCommand {
                    name: "Absolute".to_owned(),
                    path: absolute_path.to_string_lossy().into_owned(),
                    working_dir: Some(absolute_dir.to_string_lossy().into_owned()),
                    ..PluginCommand::default()
                },
            ],
        };
        let scripts = manifest.scripts(&base);
        assert_eq!(scripts.len(), 2);
        let build = &scripts[0];
        assert_eq!(build.path, base.join("scripts/build.ps1"));
        assert_eq!(build.title, "Build");
        assert_eq!(build.plugin.as_deref(), Some("Tools"));
        assert_eq!(
            build.arguments,
            vec![Argument {
                placeholder: "Target".to_owned(),
                optional: true,
                ..Argument::default()
            }]
        );
        assert_eq!(build.keywords, vec!["compile"]);
        assert_eq!(build.icon.as_deref(), Some("hammer"));
        assert!(build.output);
        assert!(build.notify);
        assert!(build.background);
        assert_eq!(build.working_dir, Some(base.join("src")));
        assert_eq!(
            build.environment,
            vec![("MODE".to_owned(), "release".to_owned())]
        );
        assert_eq!(build.timeout_seconds, Some(60));
        assert!(build.description.is_empty());

        let absolute = &scripts[1];
        assert_eq!(absolute.path, absolute_path);
        assert_eq!(absolute.working_dir, Some(absolute_dir));
        assert_eq!(absolute.plugin.as_deref(), Some("Tools"));
    }
}
