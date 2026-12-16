//! Local terminal settings. A draft is validated as a unit before replacing the
//! active settings, including conflicts with shortcuts the user did not edit.
mod bindings;
use crate::input::{FocusDirection, UiAction, translate_primary_shift_char};
use crate::theme::{Rgba, Theme};
pub use bindings::{Binding, ChordState};
use serde::Deserialize;
use std::collections::BTreeMap;
use winit::keyboard::{Key, ModifiersState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Sound {
    #[default]
    Ping,
    Alert,
    Silent,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(try_from = "Draft")]
pub struct Personalization {
    pub line_height: f32,
    pub cell_width: f32,
    pub scroll_speed: f32,
    pub sound: Sound,
    pub palette: Option<[Rgba; 16]>,
    layouts: Layouts,
    extra: bindings::Bindings,
    bindings: BTreeMap<char, UiAction>,
    swaps: BTreeMap<char, UiAction>,
}

impl Default for Personalization {
    fn default() -> Self {
        Self {
            line_height: 1.,
            cell_width: 1.,
            scroll_speed: 1.,
            sound: Sound::Ping,
            palette: None,
            layouts: Default::default(),
            extra: Default::default(),
            bindings: BTreeMap::new(),
            swaps: SWAPS
                .iter()
                .map(|&(_, key, dir)| (key, UiAction::SwapDir(dir)))
                .collect(),
        }
    }
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Draft {
    line_height: Option<f32>,
    cell_width: Option<f32>,
    scroll_speed: Option<f32>,
    sound: Sound,
    #[serde(deserialize_with = "parse_palette")]
    palette: Option<[Rgba; 16]>,
    keys: BTreeMap<String, String>,
    bindings: BTreeMap<String, String>,
    layouts: Layouts,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Layouts {
    split: LayoutStyle,
    zoomed: LayoutStyle,
}

#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct LayoutStyle {
    font_family: Option<String>,
    font_size: Option<f32>,
    cell_width: Option<f32>,
    line_height: Option<f32>,
    #[serde(deserialize_with = "parse_palette")]
    palette: Option<[Rgba; 16]>,
}

fn parse_palette<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<[Rgba; 16]>, D::Error> {
    let colors = <[String; 16]>::deserialize(d)?;
    let mut palette = [Rgba::from_rgb_u8(0, 0, 0); 16];
    for (slot, value) in palette.iter_mut().zip(colors) {
        *slot = color(&value).map_err(serde::de::Error::custom)?;
    }
    Ok(Some(palette))
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TerminalStyle<'a> {
    pub family: Option<&'a str>,
    pub size: f32,
    pub width: f32,
    pub height: f32,
    pub palette: Option<[Rgba; 16]>,
}

impl crate::config::UiConfig {
    pub fn terminal_style(&self, zoomed: bool) -> TerminalStyle<'_> {
        let base = &self.personalization;
        let style = if zoomed {
            &base.layouts.zoomed
        } else {
            &base.layouts.split
        };
        TerminalStyle {
            family: style.font_family.as_deref().or(self.font_family.as_deref()),
            size: style.font_size.unwrap_or(self.font_size),
            width: style.cell_width.unwrap_or(base.cell_width),
            height: style.line_height.unwrap_or(base.line_height),
            palette: style.palette.or(base.palette),
        }
    }
}

fn color(value: &str) -> Result<Rgba, String> {
    let bad = || format!("Expected #RRGGBB in palette, got {value:?}");
    let hex = value
        .strip_prefix('#')
        .filter(|v| v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(bad)?;
    let [_, r, g, b] = u32::from_str_radix(hex, 16)
        .map_err(|_| bad())?
        .to_be_bytes();
    Ok(Rgba::from_rgb_u8(r, g, b))
}

// These names refer to the normal Primary+Shift shortcuts. Primary is
// Command on macOS and Control on Linux and Windows.
const ACTIONS: &[(&str, char)] = &[
    ("left", 'h'),
    ("down", 'j'),
    ("up", 'k'),
    ("right", 'l'),
    ("zoom", 'z'),
    ("sidebar", 'b'),
    ("actions", 'a'),
    ("sessions", 'u'),
    ("agent_picker", 'p'),
    ("worktree", 'w'),
    ("close_workspace", 'd'),
    ("toggle_running", 'o'),
    ("close_terminal", 'x'),
    ("find", 'f'),
    ("new_workspace", 'n'),
    ("settings", 's'),
    ("copy", 'c'),
    ("paste", 'v'),
    ("forward_failure", 'e'),
    ("next_failure", 'r'),
    ("tests", 't'),
];

const SWAPS: &[(&str, char, FocusDirection)] = &[
    ("swap_left", 'h', FocusDirection::Left),
    ("swap_down", 'j', FocusDirection::Down),
    ("swap_up", 'k', FocusDirection::Up),
    ("swap_right", 'l', FocusDirection::Right),
];

fn letter(value: &str) -> Result<char, String> {
    match value.as_bytes() {
        [key]
            if key.is_ascii_alphabetic()
                && !matches!(key.to_ascii_lowercase(), b'q' | b'g' | b'y') =>
        {
            Ok(key.to_ascii_lowercase() as char)
        }
        _ => Err(format!(
            "Use one Primary+Shift letter other than the reserved G, Q or Y, got {value:?}"
        )),
    }
}

impl TryFrom<Draft> for Personalization {
    type Error = String;
    fn try_from(mut draft: Draft) -> Result<Self, String> {
        let scale = |name: &str, value: Option<f32>, min: f32, max: f32| {
            let value = value.unwrap_or(1.);
            if (min..=max).contains(&value) {
                Ok(value)
            } else {
                Err(format!("{name} must be between {min} and {max}"))
            }
        };
        for style in [&draft.layouts.split, &draft.layouts.zoomed] {
            scale("line_height", style.line_height, 0.8, 2.)?;
            scale("cell_width", style.cell_width, 0.8, 2.)?;
            if style.font_size.is_some_and(|size| {
                !(crate::config::MIN_FONT_SIZE..=crate::config::MAX_FONT_SIZE).contains(&size)
            }) {
                return Err("Layout font_size must be between 8 and 32".into());
            }
            if style
                .font_family
                .as_ref()
                .is_some_and(|name| name.trim().is_empty())
            {
                return Err("Layout font_family must be nonempty".into());
            }
        }
        let mut settings = Self {
            line_height: scale("line_height", draft.line_height, 0.8, 2.)?,
            cell_width: scale("cell_width", draft.cell_width, 0.8, 2.)?,
            scroll_speed: scale("scroll_speed", draft.scroll_speed, 0.25, 8.)?,
            sound: draft.sound,
            layouts: draft.layouts,
            palette: draft.palette,
            ..Self::default()
        };
        let mut owners = BTreeMap::new();
        for &(name, original) in ACTIONS {
            let key = match draft.keys.remove(name) {
                None => original,
                Some(value) => letter(&value)?,
            };
            if let Some(other) = owners.insert(key, name) {
                return Err(format!(
                    "Primary+Shift+{} conflicts between {other} and {name}",
                    key.to_ascii_uppercase()
                ));
            }
            if original != key {
                settings
                    .bindings
                    .entry(original)
                    .or_insert(UiAction::Ignore);
                settings
                    .bindings
                    .insert(key, translate_primary_shift_char(&original.to_string()));
            }
        }
        settings.extra = bindings::Bindings::parse(draft.bindings, &owners)?;
        settings.swaps.clear();
        for &(name, original, dir) in SWAPS {
            let key = draft
                .keys
                .remove(name)
                .map_or(Ok(original), |v| letter(&v))?;
            if settings.swaps.insert(key, UiAction::SwapDir(dir)).is_some() {
                return Err(format!("Conflicting swap shortcuts on {key}"));
            }
        }
        if let Some(key) = draft.keys.keys().next() {
            return Err(format!("Unknown shortcut {key:?}"));
        }
        Ok(settings)
    }
}

impl Personalization {
    /// Update just the controls approved in the preview, preserving live appearance and sound.
    pub fn apply_controls(&mut self, source: &Self) {
        self.layouts.clone_from(&source.layouts);
        self.extra.clone_from(&source.extra);
        self.bindings.clone_from(&source.bindings);
        self.swaps.clone_from(&source.swaps);
    }

    /// Resolve overrides only when no dialog or text editor has claimed the key.
    pub fn shortcut(&self, key: &Key, mods: ModifiersState, is_macos: bool) -> Option<UiAction> {
        let primary = if is_macos {
            ModifiersState::SUPER
        } else {
            ModifiersState::CONTROL
        };

        let Key::Character(text) = key else {
            return None;
        };
        let key = letter(text).ok()?;
        if mods == primary | ModifiersState::SHIFT | ModifiersState::ALT {
            return self.swaps.get(&key).cloned();
        }
        if mods != primary | ModifiersState::SHIFT {
            return None;
        }
        self.bindings.get(&key).cloned()
    }

    pub fn apply_palette(&self, theme: &mut Theme) {
        if let Some(colors) = self.palette {
            theme.ansi_16 = colors;
        }
    }

    /// Missing settings restore defaults. Parse errors leave every setting intact.
    pub fn reload(&mut self, contents: &str) -> Result<(), toml::de::Error> {
        let next = crate::config::UiConfig::parse(contents)?.personalization;
        *self = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn swaps_are_atomic_and_ordinary_terminal_input_is_untouched() {
        let mut prefs = Personalization::default();
        prefs
            .reload("[personalization.keys]\nzoom='F'\nfind='z'\nsettings='i'")
            .unwrap();
        for (mac, primary) in [
            (true, ModifiersState::SUPER),
            (false, ModifiersState::CONTROL),
        ] {
            let chord = primary | ModifiersState::SHIFT;
            let key = |letter: &str| Key::Character(letter.into());
            assert_eq!(
                prefs.shortcut(&key("f"), chord, mac),
                Some(UiAction::ToggleZoom)
            );
            assert_eq!(
                prefs.shortcut(&key("Z"), chord, mac),
                Some(UiAction::ToggleSearch)
            );
            assert_eq!(
                prefs.shortcut(&key("S"), chord, mac),
                Some(UiAction::Ignore)
            );
            assert_eq!(
                prefs.shortcut(&key("i"), chord, mac),
                Some(UiAction::WorkspaceSettings)
            );
            assert_eq!(prefs.shortcut(&key("i"), primary, mac), None);
        }
    }
    #[test]
    fn invalid_changes_keep_last_valid_preferences_and_empty_config_resets() {
        let mut prefs = Personalization::default();
        prefs
            .reload("[personalization]\nline_height=1.2\nsound='silent'")
            .unwrap();
        let before = prefs.clone();
        for bad in [
            "keys.zoom='f'",
            "keys.zoom='q'",
            "keys.zoom='G'",
            "keys.find='y'",
            "keys.unknown='i'",
            "cell_width=nan",
            "scroll_speed=99.0",
            "palette=['#123456']",
            "sound='shell'",
        ] {
            assert!(prefs.reload(&format!("[personalization]\n{bad}")).is_err());
            assert_eq!(prefs, before);
        }
        prefs.reload("").unwrap();
        assert_eq!(prefs, Personalization::default());
    }

    #[test]
    fn ansi_overrides_require_sixteen_valid_colors() {
        let mut prefs = Personalization::default();
        let valid = format!(
            "[personalization]\npalette=[{}]",
            ["'#12ABcd'"; 16].join(",")
        );
        prefs.reload(&valid).unwrap();
        assert_eq!(prefs.palette.unwrap()[15], Rgba::from_rgb_u8(18, 171, 205));
        assert!(prefs.reload(&valid.replace("#12ABcd", "#12ABcg")).is_err());
    }
}
