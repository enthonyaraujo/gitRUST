use egui::Color32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Token {
    Text,
    Keyword,
    Literal,
    Comment,
}

impl Token {
    pub(crate) fn color(self, background: Color32, fallback: Color32) -> Color32 {
        let [red, green, blue, _] = background.to_array();
        let light = u16::from(red) + u16::from(green) + u16::from(blue) > 384;
        match (light, self) {
            (_, Self::Text) => fallback,
            (true, Self::Keyword) => Color32::from_rgb(86, 24, 132),
            (true, Self::Literal) => Color32::from_rgb(124, 49, 0),
            (true, Self::Comment) => Color32::from_rgb(30, 86, 45),
            (false, Self::Keyword) => Color32::from_rgb(227, 189, 255),
            (false, Self::Literal) => Color32::from_rgb(255, 203, 148),
            (false, Self::Comment) => Color32::from_rgb(181, 225, 179),
        }
    }
}

pub(crate) fn tokens(mut text: &str) -> impl Iterator<Item = (&str, Token)> {
    std::iter::from_fn(move || {
        if text.is_empty() {
            return None;
        }
        let bytes = text.as_bytes();
        let (len, kind) = if text.starts_with("//") {
            (text.len(), Token::Comment)
        } else if bytes[0] == b'"' {
            let mut escaped = false;
            let end = text
                .char_indices()
                .skip(1)
                .find_map(|(index, ch)| {
                    if escaped {
                        escaped = false;
                    } else if ch == '\\' {
                        escaped = true;
                    } else if ch == '"' {
                        return Some(index + 1);
                    }
                    None
                })
                .unwrap_or(text.len());
            (end, Token::Literal)
        } else if bytes[0].is_ascii_alphanumeric() || bytes[0] == b'_' {
            let end = bytes
                .iter()
                .position(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_')
                .unwrap_or(bytes.len());
            let kind = if bytes[0].is_ascii_digit() || matches!(&text[..end], "true" | "false") {
                Token::Literal
            } else if matches!(
                &text[..end],
                "as" | "async"
                    | "await"
                    | "break"
                    | "const"
                    | "continue"
                    | "crate"
                    | "dyn"
                    | "else"
                    | "enum"
                    | "extern"
                    | "fn"
                    | "for"
                    | "if"
                    | "impl"
                    | "in"
                    | "let"
                    | "loop"
                    | "match"
                    | "mod"
                    | "move"
                    | "mut"
                    | "pub"
                    | "ref"
                    | "return"
                    | "self"
                    | "Self"
                    | "static"
                    | "struct"
                    | "super"
                    | "trait"
                    | "type"
                    | "unsafe"
                    | "use"
                    | "where"
                    | "while"
                    | "yield"
            ) {
                Token::Keyword
            } else {
                Token::Text
            };
            (end, kind)
        } else {
            let len = text
                .chars()
                .take_while(|ch| !ch.is_ascii_alphanumeric() && !matches!(ch, '_' | '/' | '"'))
                .map(char::len_utf8)
                .sum::<usize>()
                .max(1);
            (len, Token::Text)
        };
        let (current, rest) = text.split_at(len);
        text = rest;
        Some((current, kind))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Palette;

    fn luminance(color: Color32) -> f32 {
        let [r, g, b, _] = color.to_array();
        let linear = |v: u8| {
            let v = f32::from(v) / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }

    #[test]
    fn rust_tokens_are_lossless_and_use_aa_colors_on_both_diff_themes() {
        let source = "let café = \"тест\"; // a note";
        let pieces: Vec<_> = tokens(source).collect();
        assert_eq!(
            pieces.iter().map(|(text, _)| *text).collect::<String>(),
            source
        );
        assert!(pieces.contains(&("let", Token::Keyword)));
        assert!(pieces.contains(&("\"тест\"", Token::Literal)));
        assert!(pieces.contains(&("// a note", Token::Comment)));
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            let p = Palette::for_theme(theme);
            for bg in [
                p.background,
                p.surface,
                p.added_line,
                p.removed_line,
                p.added_edit,
                p.removed_edit,
            ] {
                for token in [Token::Keyword, Token::Literal, Token::Comment] {
                    let a = luminance(token.color(bg, p.text));
                    let b = luminance(bg);
                    assert!(
                        (a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5,
                        "{theme:?} {bg:?} {token:?}"
                    );
                }
            }
        }
    }
}
