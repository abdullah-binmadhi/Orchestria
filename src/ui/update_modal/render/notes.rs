use super::*;

fn append_title_and_desc(spans: &mut Vec<Span<'static>>, text: &str, theme: &ThemePalette) {
    if let Some((title, rest)) = text.split_once(": ") {
        if !title.is_empty() && title.chars().count() <= 72 {
            spans.push(Span::styled(
                format!("{}: ", title),
                Style::default().fg(theme.text).add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(
                rest.to_string(),
                Style::default().fg(theme.text),
            ));
            return;
        }
    }
    spans.push(Span::styled(
        text.to_string(),
        Style::default().fg(theme.text),
    ));
}

fn append_body_with_how_to_use(spans: &mut Vec<Span<'static>>, body: &str, theme: &ThemePalette) {
    if let Some((desc, guide)) = body.split_once("How to use:") {
        if !desc.is_empty() {
            append_title_and_desc(spans, desc, theme);
        }
        spans.push(Span::styled(
            "How to use:",
            Style::default()
                .fg(theme.warning)
                .add_modifier(Modifier::BOLD),
        ));
        spans.push(Span::styled(
            guide.to_string(),
            Style::default().fg(theme.text),
        ));
    } else {
        append_title_and_desc(spans, body, theme);
    }
}

pub(super) fn format_plain_english_bullet(note: &str, theme: &ThemePalette) -> Line<'static> {
    let trimmed = note.trim();
    for (badge, color) in [
        ("[NEW]", theme.success),
        ("[FIXED]", theme.secondary),
        ("[IMPROVED]", theme.warning),
    ] {
        if let Some(rest) = trimmed.strip_prefix(badge) {
            let mut spans = vec![
                Span::styled("  • ", Style::default().fg(color)),
                Span::styled(
                    format!("{} ", badge),
                    Style::default().fg(color).add_modifier(Modifier::BOLD),
                ),
            ];
            append_body_with_how_to_use(&mut spans, rest.trim(), theme);
            return Line::from(spans);
        }
    }
    let mut spans = vec![Span::styled("  • ", Style::default().fg(theme.primary))];
    append_body_with_how_to_use(&mut spans, trimmed, theme);
    Line::from(spans)
}
