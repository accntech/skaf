use std::fmt::Write;

use crate::model::{self, FBlock, FTable, Flow, Fmt, Img, Inline, Kind, ListCounter, Para};

/// Escape literal text so that the reader cannot mistake it for Markdown syntax.
pub fn escape(s: &str) -> String {
    let mut result = String::new();
    escaped(&mut result, s, false);
    result
}

fn escaped(out: &mut String, text: &str, table: bool) {
    for (line_no, line) in text.split('\n').enumerate() {
        if line_no > 0 {
            out.push_str(if table { " " } else { "  \n" });
        }
        let marker = (!table).then(|| block_punctuation(line)).flatten();
        for (index, ch) in line.char_indices() {
            if marker == Some(index) || matches!(ch, '\\' | '`' | '*' | '_' | '~' | '[' | ']' | '<' | '>' | '#' | '|' | '&' | '!') {
                out.push('\\');
            }
            if ch != '\r' {
                out.push(ch);
            }
        }
    }
}

// Escape list markers, rules and Setext underlines where a block can start.
fn block_punctuation(line: &str) -> Option<usize> {
    let content = line.trim_start_matches([' ', '\t']);
    let start = line.len() - content.len();
    let bytes = content.as_bytes();
    if matches!(bytes.first(), Some(b'-' | b'+' | b'=')) {
        return Some(start);
    }
    let digits = bytes.iter().take(10).take_while(|b| b.is_ascii_digit()).count();
    if (1..=9).contains(&digits) && matches!(bytes.get(digits), Some(b'.' | b')')) && bytes.get(digits + 1).is_none_or(u8::is_ascii_whitespace) {
        return Some(start + digits);
    }
    None
}

pub(super) fn write(flow: &Flow) -> String {
    let mut out = String::new();
    let mut blocks = flow.blocks.iter().peekable();
    let mut counter = ListCounter::default();
    let mut previous_list = None;
    while let Some(block) = blocks.next() {
        match block {
            FBlock::Paragraph(para) if para.kind == Kind::Code && para.list.is_none() => {
                separate(&mut out);
                let mut run = vec![para.as_ref()];
                while let Some(FBlock::Paragraph(candidate)) = blocks.peek() {
                    if candidate.kind != Kind::Code || candidate.list.is_some() {
                        break;
                    }
                    run.push(candidate);
                    blocks.next();
                }
                code(&mut out, &run);
                out.push('\n');
                previous_list = None;
                counter.reset();
            }
            FBlock::Paragraph(para) if para.list.is_some() || (para.item.is_some() && previous_list.is_some()) => {
                if let Some(list) = para.list {
                    if previous_list
                        .is_none_or(|prev: model::ListInfo| prev.level == list.level && (prev.ordered != list.ordered || prev.list != list.list))
                    {
                        separate(&mut out);
                    }
                    out.extend(std::iter::repeat_n(' ', usize::from(list.level.min(8)) * 4));
                    if list.ordered {
                        let _ = write!(out, "{}. ", counter.next(list));
                    } else {
                        out.push_str("- ");
                    }
                    previous_list = Some(list);
                } else if let Some(level) = para.item {
                    separate(&mut out);
                    out.extend(std::iter::repeat_n(' ', (usize::from(level.min(8)) + 1) * 4));
                }
                inlines(&mut out, &para.inlines, false);
                out.push('\n');
            }
            FBlock::Paragraph(para) => {
                separate(&mut out);
                paragraph(&mut out, para);
                out.push('\n');
                previous_list = None;
                counter.reset();
            }
            FBlock::Grid(table) => {
                separate(&mut out);
                write_table(&mut out, table);
                previous_list = None;
                counter.reset();
            }
        }
    }
    out
}

fn separate(out: &mut String) {
    if !out.is_empty() && !out.ends_with("\n\n") {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    }
}

fn paragraph(out: &mut String, para: &Para) {
    match para.kind {
        Kind::Heading(level) => {
            out.extend(std::iter::repeat_n('#', usize::from(level.clamp(1, 6))));
            out.push(' ');
            inlines(out, &para.inlines, false);
        }
        Kind::Title => {
            out.push_str("# ");
            inlines(out, &para.inlines, false);
        }
        Kind::Quote => {
            let mut content = String::new();
            inlines(&mut content, &para.inlines, false);
            for (i, line) in content.split('\n').enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                out.push_str("> ");
                out.push_str(line);
            }
        }
        Kind::Rule => out.push_str("---"),
        _ => inlines(out, &para.inlines, false),
    }
}

fn longest_run(text: &str, byte: u8) -> usize {
    let mut longest = 0;
    let mut current = 0;
    for next in text.bytes() {
        if next == byte {
            current += 1;
            longest = longest.max(current);
        } else {
            current = 0;
        }
    }
    longest
}

fn code(out: &mut String, paras: &[&Para]) {
    let start = out.len();
    for para in paras {
        out.push_str(&para.text());
        out.push('\n');
    }
    let mut fence = "`".repeat((longest_run(&out[start..], b'`') + 1).max(3));
    out.reserve(fence.len() * 2 + 1);
    fence.push('\n');
    out.insert_str(start, &fence);
    fence.pop();
    out.push_str(&fence);
}

fn write_table(out: &mut String, table: &FTable) {
    let columns = table.rows.iter().map(Vec::len).max().unwrap_or(0).min(63);
    if columns == 0 {
        return;
    }
    for (i, row) in table.rows.iter().enumerate() {
        out.push('|');
        for col in 0..columns {
            out.push(' ');
            if let Some(cell) = row.get(col) {
                for (index, block) in cell.blocks.iter().enumerate() {
                    if index > 0 {
                        out.push(' ');
                    }
                    match block {
                        FBlock::Paragraph(para) => inlines(out, &para.inlines, true),
                        FBlock::Grid(table) => nested_table(out, table, 0),
                    }
                }
            }
            out.push_str(" |");
        }
        out.push('\n');
        if i == 0 {
            out.push('|');
            for col in 0..columns {
                let align = row.get(col).and_then(|cell| cell.blocks.first()).and_then(|block| match block {
                    FBlock::Paragraph(para) => para.align,
                    _ => None,
                });
                out.push_str(match align {
                    Some(skaf_docs_reader_model::Align::Left) => " :--- |",
                    Some(skaf_docs_reader_model::Align::Center) => " :---: |",
                    Some(skaf_docs_reader_model::Align::Right) => " ---: |",
                    _ => " --- |",
                });
            }
            out.push('\n');
        }
    }
}

fn nested_table(out: &mut String, table: &FTable, depth: usize) {
    if depth >= model::MAX_DEPTH {
        return;
    }
    for (i, block) in table.rows.iter().flatten().flat_map(|cell| &cell.blocks).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        match block {
            FBlock::Paragraph(para) => inlines(out, &para.inlines, true),
            FBlock::Grid(table) => nested_table(out, table, depth + 1),
        }
    }
}

fn inlines(out: &mut String, inlines: &[Inline], table: bool) {
    for (index, inline) in inlines.iter().enumerate() {
        let next = inlines.get(index + 1).and_then(first_char);
        match inline {
            Inline::Text(text, fmt) | Inline::Control { text, fmt, .. } => styled(out, text, fmt, table, next),
            Inline::Ruby { base, fmt, .. } => styled(out, base, fmt, table, next),
            Inline::Field { result, fmt, .. } => styled(out, result, fmt, table, next),
            Inline::Equation { linear, .. } => escaped(out, linear, table),
            Inline::Image(img) => write_image(out, img, table),
            Inline::Anchor(name) => {
                out.push_str("<a id=\"");
                let escaped = crate::html::esc(name);
                if table {
                    out.push_str(&escaped.replace('|', "&#124;"));
                } else {
                    out.push_str(&escaped);
                }
                out.push_str("\"></a>");
            }

            Inline::Figure(alt) => {
                out.push_str("![");
                escaped(out, alt, table);
                out.push_str("]()");
            }
            _ => {}
        }
    }
}

fn first_char(inline: &Inline) -> Option<char> {
    match inline {
        Inline::Text(text, _) | Inline::Control { text, .. } => text.chars().next(),
        Inline::Field { result, .. } => result.chars().next(),
        Inline::Ruby { base, .. } => base.chars().next(),
        Inline::Equation { linear, .. } => linear.chars().next(),
        _ => None,
    }
}

fn styled(out: &mut String, text: &str, fmt: &Fmt, table: bool, next: Option<char>) {
    if let Some(link) = fmt.link.as_deref().filter(|link| safe_target(link)) {
        out.push('[');
        inline_style(out, text, fmt, table, Some(']'));
        out.push_str("](");
        target(out, link, table);
        out.push(')');
    } else {
        inline_style(out, text, fmt, table, next);
    }
}

fn inline_style(out: &mut String, text: &str, fmt: &Fmt, table: bool, next: Option<char>) {
    if fmt.code && !text.is_empty() {
        let fence = "`".repeat(longest_run(text, b'`') + 1);
        let pad = text.starts_with('`')
            || text.ends_with('`')
            || (text.chars().any(|ch| !matches!(ch, ' ' | '\n' | '\r'))
                && (text.starts_with([' ', '\r', '\n']) || text.ends_with([' ', '\r', '\n'])));
        out.push_str(&fence);
        if pad {
            out.push(' ');
        }
        let mut chars = text.chars().peekable();
        while let Some(ch) = chars.next() {
            match ch {
                '|' if table => out.push_str("\\|"),
                '\r' => {
                    chars.next_if_eq(&'\n');
                    out.push(' ');
                }
                '\n' => out.push(' '),
                _ => out.push(ch),
            }
        }
        if pad {
            out.push(' ');
        }
        out.push_str(&fence);
        return;
    }

    let content = text.trim();
    if content.is_empty() || !(fmt.bold || fmt.italic || fmt.strike) {
        escaped(out, text, table);
        return;
    }

    let start = text.len() - text.trim_start().len();
    escaped(out, &text[..start], table);
    let previous = out.chars().next_back();
    let following = text[start + content.len()..].chars().next().or(next);
    let flanking = |inside: char, outside: Option<char>| inside.is_alphanumeric() || outside.is_none_or(|ch| !ch.is_alphanumeric());
    let markdown = !previous.is_some_and(|ch| matches!(ch, '*' | '~'))
        && content.chars().next().is_some_and(|ch| flanking(ch, previous))
        && content.chars().next_back().is_some_and(|ch| flanking(ch, following));
    let delimiters = if markdown {
        [(fmt.strike, "~~", "~~"), (fmt.bold, "**", "**"), (fmt.italic, "*", "*")]
    } else {
        [(fmt.strike, "<del>", "</del>"), (fmt.bold, "<strong>", "</strong>"), (fmt.italic, "<em>", "</em>")]
    };
    for (enabled, open, _) in delimiters {
        if enabled {
            out.push_str(open);
        }
    }
    escaped(out, content, table);
    for (enabled, _, close) in delimiters.into_iter().rev() {
        if enabled {
            out.push_str(close);
        }
    }
    escaped(out, &text[start + content.len()..], table);
}

fn safe_target(link: &str) -> bool {
    skaf_docs_model::link::is_safe_href(link) && !link.chars().any(char::is_control)
}

fn target(out: &mut String, link: &str, table: bool) {
    let angled = link.chars().any(char::is_whitespace) || link.contains(['<', '>']);
    if angled {
        out.push('<');
    }
    for ch in link.chars() {
        if matches!(ch, '<' | '>' | '(' | ')' | '\\' | '&') || (ch == '|' && table) {
            out.push('\\');
        }
        out.push(ch);
    }
    if angled {
        out.push('>');
    }
}

fn write_image(out: &mut String, img: &Img, table: bool) {
    let link = img.link.as_deref().filter(|link| safe_target(link));
    if link.is_some() {
        out.push('[');
    }
    out.push_str("![");
    escaped(out, &img.alt, table);
    out.push_str("](data:");
    out.push_str(model::mime_of(&img.ext));
    out.push_str(";base64,");
    out.push_str(&model::base64_encode(&img.data));
    out.push(')');
    if let Some(link) = link {
        out.push_str("](");
        target(out, link, table);
        out.push(')');
    }
}
