use gix::{Result, bstr::ByteSlice, config};

#[derive(Default)]
pub(super) struct Colors {
    pub header: Style,
    pub detached: Style,
    pub on_branch: Style,
    pub staged: Style,
    pub changed: Style,
    pub unmerged: Style,
    pub untracked: Style,
}

impl Colors {
    pub fn from_config(repo: &gix::Repository, stdout_is_terminal: bool) -> Result<Self> {
        let config = repo.config_snapshot();
        let sections = config.plumbing();
        let status = sections
            .sections()
            .filter_map(|section| {
                let header = section.header();
                match header.subsection_name() {
                    None if header.name().eq_ignore_ascii_case(b"color") => section.value_implicit("status"),
                    None if header.name().eq_ignore_ascii_case(b"status") => section.value_implicit("color"),
                    _ => None,
                }
            })
            .last()
            .or_else(|| config.string_implicit("color.ui"));

        let enabled = match status.flatten() {
            Some(value) if value.eq_ignore_ascii_case(b"always") => true,
            Some(value) if value.eq_ignore_ascii_case(b"never") => false,
            value => {
                value
                    .filter(|value| !value.eq_ignore_ascii_case(b"auto"))
                    .map_or(Ok(true), |value| {
                        config::Boolean::try_from(value.as_bstr()).map(|value| value.0)
                    })?
                    && stdout_is_terminal
                    && std::env::var_os("TERM").is_some_and(|term| term != "dumb")
            }
        };
        if !enabled {
            return Ok(Self::default());
        }

        let slot = |key, default: &str| -> Result<Style> {
            let configured = sections
                .sections()
                .filter_map(|section| {
                    let header = section.header();
                    let (name, subsection) = (header.name(), header.subsection_name());
                    let is_palette = (name.eq_ignore_ascii_case(b"color") && subsection == Some("status".into()))
                        || (name.eq_ignore_ascii_case(b"status") && subsection == Some("color".into()));
                    if is_palette { section.value(key) } else { None }
                })
                .last();
            Ok(match configured {
                Some(value) => Style::from(config::Color::try_from(value)?),
                None => Style(default.into()),
            })
        };
        let header = slot("header", "")?;
        Ok(Self {
            on_branch: slot("onbranch", &header.0)?,
            header,
            detached: slot("nobranch", "\x1b[31m")?,
            staged: slot("updated", "\x1b[32m")?,
            changed: slot("changed", "\x1b[31m")?,
            unmerged: slot("unmerged", "\x1b[31m")?,
            untracked: slot("untracked", "\x1b[31m")?,
        })
    }
}

#[derive(Default)]
pub(super) struct Style(String);

impl Style {
    pub fn start(&self) -> &str {
        &self.0
    }

    pub fn reset(&self) -> &str {
        if self.0.is_empty() { "" } else { "\x1b[m" }
    }

    pub fn paint(&self, value: impl std::fmt::Display) -> impl std::fmt::Display {
        std::fmt::from_fn(move |f| write!(f, "{}{value}{}", self.start(), self.reset()))
    }
}

impl From<config::Color> for Style {
    fn from(color: config::Color) -> Self {
        use config::color::Attribute as Attr;

        let mut codes = Vec::new();
        if color.attributes.contains(Attr::RESET) {
            codes.push(String::new());
        }
        for (attributes, code) in [
            (Attr::BOLD, "1"),
            (Attr::DIM, "2"),
            (Attr::ITALIC, "3"),
            (Attr::UL, "4"),
            (Attr::BLINK, "5"),
            (Attr::REVERSE, "7"),
            (Attr::STRIKE, "9"),
            (Attr::NO_BOLD | Attr::NO_DIM, "22"),
            (Attr::NO_ITALIC, "23"),
            (Attr::NO_UL, "24"),
            (Attr::NO_BLINK, "25"),
            (Attr::NO_REVERSE, "27"),
            (Attr::NO_STRIKE, "29"),
        ] {
            if color.attributes.intersects(attributes) {
                codes.push(code.into());
            }
        }

        for (color, offset) in [(color.foreground, 0), (color.background, 10)] {
            use config::color::Name::*;
            let code = match color {
                None | Some(Normal) => continue,
                Some(Black) => 30,
                Some(Red) => 31,
                Some(Green) => 32,
                Some(Yellow) => 33,
                Some(Blue) => 34,
                Some(Magenta) => 35,
                Some(Cyan) => 36,
                Some(White) => 37,
                Some(Default) => 39,
                Some(BrightBlack) => 90,
                Some(BrightRed) => 91,
                Some(BrightGreen) => 92,
                Some(BrightYellow) => 93,
                Some(BrightBlue) => 94,
                Some(BrightMagenta) => 95,
                Some(BrightCyan) => 96,
                Some(BrightWhite) => 97,
                Some(Ansi(index @ 0..=7)) => 30 + index,
                Some(Ansi(index @ 8..=15)) => 90 + index - 8,
                Some(Ansi(index)) => {
                    codes.push(format!("{};5;{index}", 38 + offset));
                    continue;
                }
                Some(Rgb(r, g, b)) => {
                    codes.push(format!("{};2;{r};{g};{b}", 38 + offset));
                    continue;
                }
            };
            codes.push((code + offset).to_string());
        }
        Self(if codes.is_empty() {
            String::new()
        } else {
            format!("\x1b[{}m", codes.join(";"))
        })
    }
}
