use std::env;
use std::fs::File;
use std::io;
use std::path::PathBuf;

use serde::Deserialize;

use super::Palette;
use crate::agent::invalid;

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Preferences {
    accent: Accent,
    pub speed: Speed,
    pub settle_ms: Option<u16>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Accent {
    #[default]
    Cyan,
    Amber,
    Magenta,
    Terminal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Speed {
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
}

impl Preferences {
    pub fn load() -> io::Result<Self> {
        let Some(path) = env::var_os("RDD_PRESENTATION").filter(|path| !path.is_empty()) else {
            return Ok(Self::default());
        };
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err(invalid("RDD_PRESENTATION requires an absolute path"));
        }
        let input = File::open(&path).map_err(|error| {
            io::Error::new(error.kind(), format!("{}: {error}", path.display()))
        })?;
        let settings: Self = crate::integrate::decode(input, 4096, "presentation settings")?;
        if settings.settle_ms.is_some_and(|delay| delay > 5000) {
            return Err(invalid("presentation settle_ms must be from 0 to 5000"));
        }
        Ok(settings)
    }

    pub fn palette(self) -> Palette {
        let accent = if env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
            None
        } else {
            match self.accent {
                Accent::Cyan => Some(36),
                Accent::Amber => Some(33),
                Accent::Magenta => Some(35),
                Accent::Terminal => None,
            }
        };
        Palette {
            accent,
            attributes: true,
        }
    }
}
