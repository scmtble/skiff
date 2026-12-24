use crate::theme::ThemePalette;
use gpui::{HighlightStyle, SharedString, StyledText};
use std::ops::Range;

pub fn highlight_yaml_line(line: &str, theme: &ThemePalette) -> StyledText {
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let trimmed = line.trim_start();
    let indent = line.len() - trimmed.len();

    if trimmed.starts_with('#') {
        highlights.push((
            0..line.len(),
            HighlightStyle {
                color: Some(theme.yaml_comment),
                ..Default::default()
            },
        ));
        return StyledText::new(SharedString::from(line.to_string())).with_highlights(highlights);
    }

    if trimmed == "---" || trimmed == "..." {
        highlights.push((
            0..line.len(),
            HighlightStyle {
                color: Some(theme.yaml_punctuation),
                ..Default::default()
            },
        ));
        return StyledText::new(SharedString::from(line.to_string())).with_highlights(highlights);
    }

    let mut content_start = indent;
    if trimmed.starts_with("- ") || trimmed == "-" {
        highlights.push((
            indent..indent + 1,
            HighlightStyle {
                color: Some(theme.yaml_punctuation),
                ..Default::default()
            },
        ));
        content_start = (indent + 2).min(line.len());
    }

    let rest = &line[content_start..];
    if let Some(colon_rel) = find_yaml_colon(rest) {
        let key_end = content_start + colon_rel;
        highlights.push((
            content_start..key_end,
            HighlightStyle {
                color: Some(theme.yaml_key),
                ..Default::default()
            },
        ));
        highlights.push((
            key_end..key_end + 1,
            HighlightStyle {
                color: Some(theme.yaml_punctuation),
                ..Default::default()
            },
        ));
        let val_start = (key_end + 1).min(line.len());
        highlight_value(&line[val_start..], val_start, theme, &mut highlights);
    } else if content_start < line.len() {
        highlight_value(rest, content_start, theme, &mut highlights);
    }

    StyledText::new(SharedString::from(line.to_string())).with_highlights(highlights)
}

fn find_yaml_colon(s: &str) -> Option<usize> {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single && !in_double => return None,
            b':' if !in_single && !in_double => {
                if i + 1 == bytes.len() || bytes[i + 1] == b' ' {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

fn highlight_value(
    val: &str,
    offset: usize,
    theme: &ThemePalette,
    highlights: &mut Vec<(Range<usize>, HighlightStyle)>,
) {
    let trimmed = val.trim_start();
    if trimmed.is_empty() {
        return;
    }
    let lead = val.len() - trimmed.len();
    let start = offset + lead;

    // Handle trailing comment outside quotes
    let (value_part, comment_part) = split_trailing_comment(trimmed);
    let v_trim = value_part.trim_end();
    if !v_trim.is_empty() {
        let color = if v_trim == "{}" || v_trim == "[]" {
            theme.yaml_punctuation
        } else if v_trim.starts_with('"') || v_trim.starts_with('\'') {
            theme.yaml_string
        } else if matches!(
            v_trim,
            "true" | "True" | "TRUE" | "false" | "False" | "FALSE" | "null" | "Null" | "NULL" | "~"
        ) {
            theme.yaml_bool
        } else if v_trim.parse::<f64>().is_ok() || looks_like_yaml_date(v_trim) {
            theme.yaml_number
        } else {
            theme.yaml_string
        };
        highlights.push((
            start..start + v_trim.len(),
            HighlightStyle {
                color: Some(color),
                ..Default::default()
            },
        ));
    }

    if let Some(c_rel) = comment_part {
        let c_start = start + c_rel;
        if c_start < offset + val.len() {
            highlights.push((
                c_start..offset + val.len(),
                HighlightStyle {
                    color: Some(theme.yaml_comment),
                    ..Default::default()
                },
            ));
        }
    }
}

fn split_trailing_comment(s: &str) -> (&str, Option<usize>) {
    let mut in_single = false;
    let mut in_double = false;
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'\'' if !in_double => in_single = !in_single,
            b'"' if !in_single => in_double = !in_double,
            b'#' if !in_single && !in_double && i > 0 && bytes[i - 1] == b' ' => {
                return (&s[..i], Some(i));
            }
            _ => {}
        }
    }
    (s, None)
}

fn looks_like_yaml_date(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 10
        && b[0].is_ascii_digit()
        && b[1].is_ascii_digit()
        && b[2].is_ascii_digit()
        && b[3].is_ascii_digit()
        && b[4] == b'-'
        && b[5].is_ascii_digit()
        && b[6].is_ascii_digit()
        && b[7] == b'-'
        && b[8].is_ascii_digit()
        && b[9].is_ascii_digit()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_yaml_highlight_runs() {
        let theme = ThemePalette::dark();
        let _ = highlight_yaml_line("  replicas: 3 # scale", &theme);
        let _ = highlight_yaml_line("  image: nginx:latest", &theme);
        let _ = highlight_yaml_line("- name: app", &theme);
        let _ = highlight_yaml_line("# comment", &theme);
        let _ = highlight_yaml_line("---", &theme);
    }
}
