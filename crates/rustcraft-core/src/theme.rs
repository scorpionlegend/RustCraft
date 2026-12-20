//! Editable color theme.
//!
//! Like VS Code's `settings.json` customization, users can edit a plain
//! `theme.toml` file in the RustCraft config directory. Any subset of colors
//! may be specified: missing keys fall back to the default dark theme.
//! Values are `#rrggbb` strings.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;

/// File name inside the RustCraft config directory.
pub const THEME_FILE_NAME: &str = "theme.toml";

/// Complete color theme: IDE chrome plus syntax colors.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeConfig {
    #[serde(default)]
    pub ui: UiColors,
    #[serde(default)]
    pub syntax: SyntaxColors,
}

/// Colors of the IDE chrome.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiColors {
    pub background: String,
    pub panel: String,
    pub panel_alt: String,
    pub border: String,
    pub hover: String,
    pub selection: String,
    pub text: String,
    pub text_muted: String,
    pub text_faint: String,
    pub accent: String,
    pub accent_soft: String,
    pub success: String,
    pub warning: String,
    pub error: String,
    pub info: String,
    pub overlay: String,
}

/// Colors used for syntax highlighting.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SyntaxColors {
    pub comment: String,
    pub keyword: String,
    pub type_name: String,
    pub function: String,
    pub macro_name: String,
    pub string: String,
    pub number: String,
    pub lifetime: String,
    pub attribute: String,
    pub operator: String,
    pub punctuation: String,
    pub identifier: String,
}

impl Default for UiColors {
    fn default() -> Self {
        Self {
            background: "#1b1c20".into(),
            panel: "#24262b".into(),
            panel_alt: "#1f2126".into(),
            border: "#34373e".into(),
            hover: "#2e3138".into(),
            selection: "#333a4a".into(),
            text: "#d7dae0".into(),
            text_muted: "#8b909b".into(),
            text_faint: "#626771".into(),
            accent: "#e8a33d".into(),
            accent_soft: "#3d3222".into(),
            success: "#6fbf73".into(),
            warning: "#e0b34d".into(),
            error: "#e5534b".into(),
            info: "#58a6d6".into(),
            overlay: "#121317".into(),
        }
    }
}

impl Default for SyntaxColors {
    fn default() -> Self {
        Self {
            comment: "#6a707c".into(),
            keyword: "#e8a33d".into(),
            type_name: "#56c4c4".into(),
            function: "#7fb4e8".into(),
            macro_name: "#d98fd8".into(),
            string: "#a8c97f".into(),
            number: "#e0b34d".into(),
            lifetime: "#c98f5a".into(),
            attribute: "#9a8fd8".into(),
            operator: "#b8bcc6".into(),
            punctuation: "#8b909b".into(),
            identifier: "#d7dae0".into(),
        }
    }
}

/// Parse `#rrggbb` (or `rrggbb`) into RGB components.
pub fn parse_hex_color(value: &str) -> Option<(u8, u8, u8)> {
    let hex = value.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
    Some((r, g, b))
}

impl ThemeConfig {
    /// Default theme location: `<config dir>/theme.toml`.
    pub fn default_path() -> Option<PathBuf> {
        directories::ProjectDirs::from("dev", "rustcraft", "RustCraft")
            .map(|dirs| dirs.config_dir().join(THEME_FILE_NAME))
    }

    /// Load a theme, merging user keys over the defaults.
    ///
    /// A missing file yields the default theme. Partial files are supported:
    /// only the keys present are overridden.
    pub fn load(path: &Path) -> Result<Self, CoreError> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let raw = std::fs::read_to_string(path)?;
        let user: toml::Value = toml::from_str(&raw)?;
        let mut merged =
            toml::Value::try_from(Self::default()).map_err(|err| CoreError::InvalidConfig(err.to_string()))?;
        merge_values(&mut merged, user);
        merged
            .try_into()
            .map_err(|err: toml::de::Error| CoreError::InvalidConfig(err.to_string()))
    }

    /// Write the theme as TOML, creating parent directories.
    pub fn save(&self, path: &Path) -> Result<(), CoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let raw = toml::to_string_pretty(self)?;
        std::fs::write(path, raw)?;
        Ok(())
    }

    /// Color keys whose value is not a valid `#rrggbb` color.
    pub fn invalid_colors(&self) -> Vec<&'static str> {
        let mut invalid = Vec::new();
        let ui = [
            ("ui.background", &self.ui.background),
            ("ui.panel", &self.ui.panel),
            ("ui.panel_alt", &self.ui.panel_alt),
            ("ui.border", &self.ui.border),
            ("ui.hover", &self.ui.hover),
            ("ui.selection", &self.ui.selection),
            ("ui.text", &self.ui.text),
            ("ui.text_muted", &self.ui.text_muted),
            ("ui.text_faint", &self.ui.text_faint),
            ("ui.accent", &self.ui.accent),
            ("ui.accent_soft", &self.ui.accent_soft),
            ("ui.success", &self.ui.success),
            ("ui.warning", &self.ui.warning),
            ("ui.error", &self.ui.error),
            ("ui.info", &self.ui.info),
            ("ui.overlay", &self.ui.overlay),
        ];
        for (key, value) in ui {
            if parse_hex_color(value).is_none() {
                invalid.push(key);
            }
        }
        let syntax = [
            ("syntax.comment", &self.syntax.comment),
            ("syntax.keyword", &self.syntax.keyword),
            ("syntax.type_name", &self.syntax.type_name),
            ("syntax.function", &self.syntax.function),
            ("syntax.macro_name", &self.syntax.macro_name),
            ("syntax.string", &self.syntax.string),
            ("syntax.number", &self.syntax.number),
            ("syntax.lifetime", &self.syntax.lifetime),
            ("syntax.attribute", &self.syntax.attribute),
            ("syntax.operator", &self.syntax.operator),
            ("syntax.punctuation", &self.syntax.punctuation),
            ("syntax.identifier", &self.syntax.identifier),
        ];
        for (key, value) in syntax {
            if parse_hex_color(value).is_none() {
                invalid.push(key);
            }
        }
        invalid
    }
}

/// Recursively merge `overlay` into `base` (tables merge, everything else
/// replaces).
fn merge_values(base: &mut toml::Value, overlay: toml::Value) {
    match (base, overlay) {
        (toml::Value::Table(base_table), toml::Value::Table(overlay_table)) => {
            for (key, value) in overlay_table {
                match base_table.get_mut(&key) {
                    Some(existing) => merge_values(existing, value),
                    None => {
                        base_table.insert(key, value);
                    }
                }
            }
        }
        (base, overlay) => *base = overlay,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_colors() {
        assert_eq!(parse_hex_color("#e8a33d"), Some((0xe8, 0xa3, 0x3d)));
        assert_eq!(parse_hex_color("e8a33d"), Some((0xe8, 0xa3, 0x3d)));
        assert_eq!(parse_hex_color("#fff"), None);
        assert_eq!(parse_hex_color("not a color"), None);
        assert_eq!(parse_hex_color("#gggggg"), None);
    }

    #[test]
    fn defaults_are_valid_colors() {
        assert!(ThemeConfig::default().invalid_colors().is_empty());
    }

    #[test]
    fn partial_file_overrides_only_given_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("theme.toml");
        std::fs::write(
            &path,
            r##"
[syntax]
keyword = "#ff0000"

[ui]
accent = "#00ff00"
"##,
        )
        .unwrap();

        let theme = ThemeConfig::load(&path).unwrap();
        assert_eq!(theme.syntax.keyword, "#ff0000");
        assert_eq!(theme.ui.accent, "#00ff00");
        // Untouched keys keep their defaults.
        assert_eq!(theme.syntax.comment, SyntaxColors::default().comment);
        assert_eq!(theme.ui.background, UiColors::default().background);
    }

    #[test]
    fn missing_file_is_default() {
        let dir = tempfile::tempdir().unwrap();
        let theme = ThemeConfig::load(&dir.path().join("nope.toml")).unwrap();
        assert_eq!(theme, ThemeConfig::default());
    }

    #[test]
    fn reports_invalid_colors() {
        let mut theme = ThemeConfig::default();
        theme.ui.accent = "orange".into();
        theme.syntax.keyword = "#12345".into();
        let invalid = theme.invalid_colors();
        assert!(invalid.contains(&"ui.accent"));
        assert!(invalid.contains(&"syntax.keyword"));
    }

    #[test]
    fn roundtrips_through_toml() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("theme.toml");
        let mut theme = ThemeConfig::default();
        theme.syntax.string = "#abcdef".into();
        theme.save(&path).unwrap();
        assert_eq!(ThemeConfig::load(&path).unwrap(), theme);
    }
}
