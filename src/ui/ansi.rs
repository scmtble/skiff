use crate::theme::ThemePalette;
use gpui::{Hsla, rgb};

#[derive(Debug, Clone, PartialEq)]
pub struct StyledSpan {
    pub text: String,
    pub color: Option<Hsla>,
    pub bold: bool,
}

/// Strip ANSI escape codes and split a log line into colored spans using Skiff's ANSI tokens.
pub fn parse_ansi_line(input: &str, theme: &ThemePalette) -> Vec<StyledSpan> {
    let mut spans = Vec::new();
    let mut current_color: Option<Hsla> = None;
    let mut bold = false;
    let mut buf = String::new();
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next(); // consume '['
            if !buf.is_empty() {
                spans.push(StyledSpan {
                    text: std::mem::take(&mut buf),
                    color: current_color,
                    bold,
                });
            }
            let mut seq = String::new();
            while let Some(&nc) = chars.peek() {
                chars.next();
                if nc.is_ascii_alphabetic() {
                    if nc == 'm' {
                        for code in seq.split(';').filter_map(|s| {
                            if s.is_empty() { Some(0) } else { s.parse::<u16>().ok() }
                        }) {
                            match code {
                                0 => {
                                    current_color = None;
                                    bold = false;
                                }
                                1 => bold = true,
                                22 => bold = false,
                                30 => current_color = Some(theme.text_placeholder),
                                31 | 91 => current_color = Some(theme.ansi_red),
                                32 | 92 => current_color = Some(theme.ansi_green),
                                33 | 93 => current_color = Some(theme.ansi_yellow),
                                34 | 94 => current_color = Some(theme.ansi_blue),
                                35 | 95 => current_color = Some(theme.ansi_magenta),
                                36 | 96 => current_color = Some(theme.ansi_cyan),
                                37 | 97 => current_color = Some(theme.text_default),
                                39 => current_color = None,
                                _ => {}
                            }
                        }
                    }
                    break;
                }
                seq.push(nc);
            }
        } else {
            buf.push(c);
        }
    }

    if !buf.is_empty() || spans.is_empty() {
        spans.push(StyledSpan {
            text: buf,
            color: current_color,
            bold,
        });
    }
    spans
}

pub fn vt100_color_to_hsla(color: vt100::Color, is_bg: bool, theme: &ThemePalette) -> Hsla {
    match color {
        vt100::Color::Default => {
            if is_bg {
                theme.terminal_bg
            } else {
                theme.terminal_fg
            }
        }
        vt100::Color::Idx(idx) => match idx {
            0 => rgb(0x27272a).into(),
            1 | 9 => theme.ansi_red,
            2 | 10 => theme.ansi_green,
            3 | 11 => theme.ansi_yellow,
            4 | 12 => theme.ansi_blue,
            5 | 13 => theme.ansi_magenta,
            6 | 14 => theme.ansi_cyan,
            7 => rgb(0xd4d4d8).into(),
            8 => rgb(0x71717b).into(),
            15 => rgb(0xffffff).into(),
            16..=231 => {
                let n = idx - 16;
                let r = (n / 36) * 51;
                let g = ((n % 36) / 6) * 51;
                let b = (n % 6) * 51;
                rgb(((r as u32) << 16) | ((g as u32) << 8) | (b as u32)).into()
            }
            232..=255 => {
                let v = 8 + (idx - 232) as u32 * 10;
                rgb((v << 16) | (v << 8) | v).into()
            }
        },
        vt100::Color::Rgb(r, g, b) => {
            rgb(((r as u32) << 16) | ((g as u32) << 8) | (b as u32)).into()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_ansi_line() {
        let theme = ThemePalette::dark();
        let spans = parse_ansi_line("\x1b[32mINFO\x1b[0m server started \x1b[31mERR\x1b[0m", &theme);
        assert_eq!(spans.len(), 3);
        assert_eq!(spans[0].text, "INFO");
        assert_eq!(spans[0].color, Some(theme.ansi_green));
        assert_eq!(spans[1].text, " server started ");
        assert_eq!(spans[1].color, None);
        assert_eq!(spans[2].text, "ERR");
        assert_eq!(spans[2].color, Some(theme.ansi_red));
    }
}
