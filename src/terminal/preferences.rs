use std::env;
use std::fs::File;
use std::io;
use std::path::PathBuf;

use serde::Deserialize;

use super::view::{self, Color, Palette};
use crate::agent::invalid;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    /// Overrides the theme's result color.
    accent: Option<Accent>,
    theme: Theme,
    pub speed: Speed,
    pub settle_ms: Option<u16>,
    glyphs: Glyphs,
    graphics: Graphics,
    ambiguous_width: AmbiguousWidth,
    hints: bool,
    headings: Headings,
}

/// Headings above instruments, such as `RDD / WATCH`. Dimension labels
/// such as MODEL always stay: they say what each instrument decides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Headings {
    /// When the pane has rows to spare.
    #[default]
    Auto,
    Shown,
    Hidden,
}

/// A coherent set of colors for the instruments' roles.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Theme {
    /// Cyan results on the terminal's own colors.
    #[default]
    Classic,
    /// Red results and blue motion, legible on light and dark backgrounds.
    /// Named `mark` before the repository mark became monochrome, and still
    /// accepted by that name.
    #[serde(alias = "mark")]
    Signal,
    /// The terminal's foreground and attributes, with a theme color only for
    /// warnings.
    Terminal,
    /// Attributes only.
    Mono,
}

impl Theme {
    fn describe(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Signal => "signal",
            Self::Terminal => "terminal",
            Self::Mono => "mono",
        }
    }
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            accent: None,
            theme: Theme::default(),
            speed: Speed::default(),
            settle_ms: None,
            glyphs: Glyphs::default(),
            graphics: Graphics::default(),
            ambiguous_width: AmbiguousWidth::default(),
            hints: true,
            headings: Headings::default(),
        }
    }
}

/// A named accent, a 256-color index, or `#rrggbb`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Accent {
    #[default]
    Cyan,
    Amber,
    Magenta,
    Terminal,
    Custom(Color),
}

impl<'de> Deserialize<'de> for Accent {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Value {
            Index(u8),
            Text(String),
        }
        let text = match Value::deserialize(deserializer)? {
            Value::Index(index) => return Ok(Self::Custom(Color::Indexed(index))),
            Value::Text(text) => text,
        };
        Ok(match text.as_str() {
            "cyan" => Self::Cyan,
            "amber" => Self::Amber,
            "magenta" => Self::Magenta,
            "terminal" => Self::Terminal,
            _ => {
                let hex = text
                    .strip_prefix('#')
                    .filter(|hex| hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
                    .ok_or_else(|| {
                        serde::de::Error::custom(
                            "accent takes cyan, amber, magenta, terminal, a color index from 0 to 255, or #rrggbb",
                        )
                    })?;
                let channel = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).unwrap_or(0);
                Self::Custom(Color::Rgb(channel(0), channel(2), channel(4)))
            }
        })
    }
}

impl Accent {
    fn color(self) -> Option<Color> {
        match self {
            Self::Cyan => Some(Color::Theme(36)),
            Self::Amber => Some(Color::Theme(33)),
            Self::Magenta => Some(Color::Theme(35)),
            Self::Terminal => None,
            Self::Custom(color) => Some(color),
        }
    }

    fn describe(self) -> String {
        match self {
            Self::Cyan => "cyan".into(),
            Self::Amber => "amber".into(),
            Self::Magenta => "magenta".into(),
            Self::Terminal => "terminal".into(),
            Self::Custom(Color::Indexed(index)) => format!("color {index}"),
            Self::Custom(Color::Rgb(r, g, b)) => format!("#{r:02x}{g:02x}{b:02x}"),
            Self::Custom(Color::Theme(code)) => format!("theme color {code}"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Speed {
    Slow,
    #[default]
    Normal,
    Fast,
    Off,
}

impl Speed {
    pub fn factor(self) -> f64 {
        match self {
            Self::Slow => 0.65,
            Self::Normal | Self::Off => 1.0,
            Self::Fast => 1.65,
        }
    }

    fn describe(self) -> &'static str {
        match self {
            Self::Slow => "slow",
            Self::Normal => "normal",
            Self::Fast => "fast",
            Self::Off => "off",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Glyphs {
    #[default]
    Unicode,
    Ascii,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Graphics {
    #[default]
    Subcells,
    Characters,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum AmbiguousWidth {
    #[default]
    Narrow,
    Wide,
}

/// Where the preferences come from.
pub enum Source {
    /// The file `RDD_PRESENTATION` names.
    Named(PathBuf),
    /// The per-user file, which exists.
    User(PathBuf),
    /// No file: built-in defaults. Holds the per-user path, if one applies.
    Defaults(Option<PathBuf>),
}

impl Source {
    pub fn find() -> io::Result<Self> {
        if let Some(path) = env::var_os("RDD_PRESENTATION").filter(|path| !path.is_empty()) {
            let path = PathBuf::from(path);
            if !path.is_absolute() {
                return Err(invalid("RDD_PRESENTATION requires an absolute path"));
            }
            return Ok(Self::Named(path));
        }
        let path = user_file();
        Ok(match path {
            Some(path) if path.is_file() => Self::User(path),
            path => Self::Defaults(path),
        })
    }
}

/// `presentation.json` in the per-user configuration directory.
fn user_file() -> Option<PathBuf> {
    Some(crate::configure::user_directory()?.join("presentation.json"))
}

impl Preferences {
    pub fn load() -> io::Result<Self> {
        Self::read(&Source::find()?)
    }

    pub fn read(source: &Source) -> io::Result<Self> {
        let path = match source {
            Source::Named(path) | Source::User(path) => path,
            Source::Defaults(_) => return Ok(Self::default()),
        };
        let input = File::open(path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        let settings: Self = crate::integrate::decode(input, 4096, "presentation settings")
            .map_err(|error| invalid(format!("{}: {error}", path.display())))?;
        if settings.settle_ms.is_some_and(|delay| delay > 5000) {
            return Err(invalid("presentation settle_ms must be from 0 to 5000"));
        }
        Ok(settings)
    }

    /// Use these preferences on the current thread and return its palette.
    pub fn prepare(self) -> Palette {
        view::use_style(
            self.glyphs == Glyphs::Ascii,
            self.ambiguous_width == AmbiguousWidth::Wide,
        );
        let (result, motion, held, warning) = match self.theme {
            Theme::Classic => (Some(Color::Theme(36)), None, None, Some(Color::Theme(33))),
            Theme::Signal => (
                Some(Color::Rgb(226, 42, 46)),
                Some(Color::Rgb(36, 96, 214)),
                Some(Color::Rgb(122, 134, 168)),
                Some(Color::Theme(33)),
            ),
            Theme::Terminal => (None, None, None, Some(Color::Theme(33))),
            Theme::Mono => (None, None, None, None),
        };
        let result = self.accent.map_or(result, Accent::color);
        let color = |role: Option<Color>| role.filter(|_| !no_color());
        Palette {
            subcells: self.graphics == Graphics::Subcells
                && self.glyphs == Glyphs::Unicode
                && self.ambiguous_width == AmbiguousWidth::Narrow,
            accent: color(result),
            motion: color(motion),
            held: color(held),
            warning: color(warning),
            attributes: true,
            hints: self.hints,
            headings: match self.headings {
                Headings::Auto => None,
                Headings::Shown => Some(true),
                Headings::Hidden => Some(false),
            },
        }
    }

    /// The effective settings, one per line.
    pub fn describe(&self) -> Vec<(&'static str, String)> {
        let mut accent = self
            .accent
            .map_or_else(|| "from the theme".to_owned(), Accent::describe);
        if no_color() && self.theme != Theme::Mono {
            accent.push_str(" (NO_COLOR uses terminal colors)");
        }
        vec![
            ("theme", self.theme.describe().into()),
            (
                "graphics",
                if self.graphics == Graphics::Subcells
                    && self.glyphs == Glyphs::Unicode
                    && self.ambiguous_width == AmbiguousWidth::Narrow
                {
                    "subcells"
                } else {
                    "characters"
                }
                .into(),
            ),
            ("accent", accent),
            ("speed", self.speed.describe().into()),
            (
                "settle",
                self.settle_ms
                    .map_or_else(|| "instrument default".into(), |ms| format!("{ms} ms")),
            ),
            (
                "glyphs",
                match self.glyphs {
                    Glyphs::Unicode if self.ambiguous_width == AmbiguousWidth::Wide => {
                        "ascii (wide ambiguous width)"
                    }
                    Glyphs::Unicode => "unicode",
                    Glyphs::Ascii => "ascii",
                }
                .into(),
            ),
            (
                "ambiguous_width",
                match self.ambiguous_width {
                    AmbiguousWidth::Narrow => "narrow",
                    AmbiguousWidth::Wide => "wide",
                }
                .into(),
            ),
            ("hints", if self.hints { "on" } else { "off" }.into()),
            (
                "headings",
                match self.headings {
                    Headings::Auto => "when there is room",
                    Headings::Shown => "shown",
                    Headings::Hidden => "hidden",
                }
                .into(),
            ),
        ]
    }
}

fn no_color() -> bool {
    env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<Preferences, serde_json::Error> {
        serde_json::from_str(text)
    }

    #[test]
    fn accents_accept_names_indices_and_hex() {
        assert_eq!(
            parse(r#"{"accent":"amber"}"#).unwrap().accent,
            Some(Accent::Amber)
        );
        assert_eq!(
            parse(r#"{"accent":208}"#).unwrap().prepare().accent,
            Some(Color::Indexed(208))
        );
        assert_eq!(
            parse(r##"{"accent":"#FF5f00","theme":"signal"}"##)
                .unwrap()
                .prepare()
                .accent,
            Some(Color::Rgb(255, 95, 0))
        );
        for bad in [
            r#"{"accent":256}"#,
            r##"{"accent":"#ff5f0"}"##,
            r#"{"accent":"red"}"#,
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        // Themes set every role; mono sets none, and an accent still wins.
        let signal = parse(r#"{"theme":"signal"}"#).unwrap().prepare();
        assert!(signal.motion.is_some() && signal.held.is_some());
        // Its former name still selects it, and it reports the current one.
        let former = parse(r#"{"theme":"mark"}"#).unwrap();
        assert_eq!(former.prepare().motion, signal.motion);
        assert!(former.describe().contains(&("theme", "signal".to_owned())));
        let mono = parse(r#"{"theme":"mono"}"#).unwrap().prepare();
        assert!(mono.accent.is_none() && mono.warning.is_none());
        assert!(parse(r#"{"theme":"neon"}"#).is_err());
    }

    #[test]
    fn glyphs_and_hints_shape_the_palette_without_touching_anything_else() {
        let preferences = parse(r#"{"glyphs":"ascii","hints":false}"#).unwrap();
        let palette = preferences.prepare();
        assert!(!palette.hints);
        assert!(!palette.subcells());
        assert_eq!(view::glyphs().rule, "-");
        assert_eq!(view::clip("abcdef", 4), "abc~");
        Preferences::default().prepare();
        assert_eq!(view::glyphs().rule, "─");
        assert!(Preferences::default().prepare().subcells());
        assert!(
            !parse(r#"{"graphics":"characters"}"#)
                .unwrap()
                .prepare()
                .subcells()
        );
        assert_eq!(view::glyphs().rule, "─");
        assert!(parse(r#"{"glyphs":"braille"}"#).is_err());
        // Headings follow the room unless chosen.
        assert_eq!(Preferences::default().prepare().headings, None);
        let shown = parse(r#"{"headings":"shown"}"#).unwrap().prepare();
        assert!(shown.heading(3, 9));
        let hidden = parse(r#"{"headings":"hidden"}"#).unwrap().prepare();
        assert!(!hidden.heading(80, 9));
        assert!(Palette::plain().heading(13, 9) && !Palette::plain().heading(12, 9));
        assert!(parse(r#"{"headings":"sometimes"}"#).is_err());
        assert!(parse(r#"{"layout":"grid"}"#).is_err());
    }
}
