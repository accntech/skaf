//! Self-contained report. Only constant HTML is added without escaping.
use crate::{Category, Report, Status, Words};
use std::fmt::Write;

pub const REPORT_WORDS: &[&str] = &[
    "Accessibility Report",
    "Filename",
    "Report created",
    "Summary",
    "Detailed Report",
    "Rule Name",
    "Status",
    "Description",
    "The checker found problems which may prevent the document from being fully accessible.",
    "The checker found no problems in this document.",
];

fn html(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}
pub fn report_html(report: &Report, file_name: &str, date: &str, lang: &str, words: Words) -> String {
    let title = html(&words("Accessibility Report"));
    let mut out = String::with_capacity(8192);
    let _ = writeln!(
        out,
        r#"<!doctype html>
<html lang="{}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width"><title>{title}</title>
<style>body{{font:1rem/1.55 system-ui,sans-serif;max-width:68rem;margin:2rem auto;padding:0 1rem;color:#1b2935}}h2{{border-bottom:2px solid #bb491e}}table{{border-collapse:collapse;width:100%}}th,td{{padding:.6em;text-align:left;vertical-align:top;border-bottom:1px solid #cad3dc;overflow-wrap:anywhere}}thead{{background:#edf2f5}}.Failed{{color:#a33219;font-weight:700}}.Passed{{color:#13653e}}tr{{break-inside:avoid}}h3{{break-after:avoid}}</style>
</head><body><main><h1>{title}</h1>"#,
        html(lang)
    );
    let _ = writeln!(
        out,
        "<p>{} <b>{}</b><br>{} {}</p><h2>{}</h2>",
        html(&words("Filename")),
        html(file_name),
        html(&words("Report created")),
        html(date),
        html(&words("Summary"))
    );
    let counts = [Status::Manual, Status::Skipped, Status::Passed, Status::Failed].map(|s| (html(&words(s.label())), report.count(s)));
    let summary = if counts[3].1 != 0 {
        html(&words("The checker found problems which may prevent the document from being fully accessible."))
    } else if let Some((label, n)) = counts[..2].iter().find(|(_, c)| *c != 0) {
        format!("{label}: {n}")
    } else {
        html(&words("The checker found no problems in this document."))
    };
    let _ = writeln!(out, "<p>{summary}</p><ul>");
    for (label, n) in counts {
        let _ = write!(out, "<li>{label}: {n}</li>");
    }
    let _ = writeln!(out, "</ul><h2>{}</h2>", html(&words("Detailed Report")));
    let headers = [words("Rule Name"), words("Status"), words("Description")].map(|s| html(&s));
    for group in Category::ALL {
        let _ = write!(out, "<h3>{}</h3><table><thead><tr>", html(&words(group.label())));
        for label in &headers {
            let _ = write!(out, r#"<th scope="col">{label}</th>"#);
        }
        out.push_str("</tr></thead><tbody>");
        for row in report.in_category(group) {
            let _ = write!(
                out,
                r#"<tr><th scope="row">{}</th><td class="{:?}">{}</td><td>{}"#,
                html(&words(row.rule.name())),
                row.status,
                html(&words(row.status.label())),
                html(&words(row.rule.description()))
            );
            if !row.findings.is_empty() {
                out.push_str("<ul>");
                for finding in &row.findings {
                    let _ = write!(out, "<li>{}</li>", html(&finding.said(words)));
                }
                out.push_str("</ul>");
            }
            out.push_str("</td></tr>");
        }
        out.push_str("</tbody></table>");
    }
    out.push_str("</main></body></html>\n");
    out
}
