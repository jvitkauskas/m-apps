// SPDX-License-Identifier: MIT
//! What the person chose for the launcher, in /MBOOT/SETTINGS.TXT: lines of `name=value`. The Settings app writes it,
//! and the launcher reads it. What's missing or isn't known is as it is without the file.

/// Its path, for `kit::fat::files`.
pub const FILE: &str = "MBOOT/SETTINGS.TXT";
/// Its name in /MBOOT, for `kit::fat`'s Volume.
pub const NAME: &[u8; 11] = b"SETTINGSTXT";
/// How much of it is read.
pub const MOST: usize = 512;

/// How the launcher shows the apps.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum View {
    /// Six at a time, and what the marked one is.
    List,
    /// Nine at a time, an icon and a name.
    Icons,
    /// Three at a time, each with what it is.
    Tiles,
}

impl View {
    pub const ALL: [View; 3] = [View::List, View::Icons, View::Tiles];

    pub fn name(self) -> &'static str {
        match self {
            View::Icons => "Icons",
            View::List => "List",
            View::Tiles => "Tiles",
        }
    }

    pub fn next(self) -> View {
        match self {
            View::List => View::Icons,
            View::Icons => View::Tiles,
            View::Tiles => View::List,
        }
    }
}

/// The launcher's colours, and those of the apps it starts.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Theme {
    Light,
    Dark,
}

impl Theme {
    pub const ALL: [Theme; 2] = [Theme::Light, Theme::Dark];

    pub fn name(self) -> &'static str {
        if self == Theme::Dark { "Dark" } else { "Light" }
    }

    pub fn next(self) -> Theme {
        if self == Theme::Dark { Theme::Light } else { Theme::Dark }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    pub menu: View,
    pub theme: Theme,
}

impl Settings {
    pub const DEFAULT: Settings = Settings { menu: View::List, theme: Theme::Light };

    pub fn read(text: &[u8]) -> Settings {
        let mut s = Settings::DEFAULT;
        for line in text.split(|&c| c == b'\n' || c == b'\r') {
            let Some(at) = line.iter().position(|&c| c == b'=') else { continue };
            let (name, value) = (line[..at].trim_ascii(), line[at + 1..].trim_ascii());
            if name.eq_ignore_ascii_case(b"menu")
                && let Some(view) = View::ALL.into_iter().find(|v| value.eq_ignore_ascii_case(v.name().as_bytes()))
            {
                s.menu = view;
            }
            if name.eq_ignore_ascii_case(b"theme")
                && let Some(theme) = Theme::ALL.into_iter().find(|t| value.eq_ignore_ascii_case(t.name().as_bytes()))
            {
                s.theme = theme;
            }
        }
        s
    }

    /// The file's text into `out`: how long it is.
    pub fn write(&self, out: &mut [u8; 64]) -> usize {
        let mut n = 0;
        for part in ["menu=", self.menu.name(), "\r\ntheme=", self.theme.name(), "\r\n"] {
            out[n..n + part.len()].copy_from_slice(part.as_bytes());
            n += part.len();
        }
        n
    }
}
