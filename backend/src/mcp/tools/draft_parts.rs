//! HTML in AI agents' drafts (`create_draft`, `draft_reply`; docs/mcp.md
//! "Drafts"). The HTML an agent writes is sanitized here, on the server (the
//! agent is not Rave's editor), with the rules the web app's `sanitizeHtml`
//! uses for HTML it puts into its own pages: no scripts, event handlers,
//! forms, frames, `<style>` or `<link>`; inline styles stay. Links and images
//! only to the web (http, https) and mailto:, never relative, so no `cid:` or
//! Rave URL (`/api/inline/...`) brings other mail's images in.

use std::collections::HashSet;

use super::ToolError;

/// Longest HTML body an agent may give (characters, before sanitizing).
pub const MAX_DRAFT_HTML: usize = 200_000;

/// Agent HTML made safe for a draft (see the module comment).
pub fn sanitize_html(html: &str) -> String {
    ammonia::Builder::default()
        .add_tags(["font"])
        .add_tag_attributes("font", ["color", "face", "size"])
        .add_tag_attributes("table", ["width", "border", "cellpadding", "cellspacing", "align"])
        .add_tag_attributes("td", ["width", "align", "valign"])
        .add_tag_attributes("th", ["width", "align", "valign"])
        .add_generic_attributes(["style", "dir"])
        .url_schemes(HashSet::from(["http", "https", "mailto"]))
        .url_relative(ammonia::UrlRelative::Deny)
        .clean(html)
        .to_string()
}

/// The agent's HTML, sanitized; refused when too long, or when it still
/// names Rave's inline-image URLs (in a style or text: Send would attach the
/// image they name).
pub fn clean_html(html: &str) -> Result<String, ToolError> {
    if html.chars().count() > MAX_DRAFT_HTML {
        return Err(format!("The HTML may be at most {MAX_DRAFT_HTML} characters").into());
    }
    let clean = sanitize_html(html);
    if clean.contains("/api/inline/") {
        return Err("The HTML refers to Rave's own image URLs (/api/inline/...); leave them out".into());
    }
    Ok(clean)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The original quoted below an HTML reply, as the web's reply quote looks
/// (`buildReplyQuoteHtml`), with the original's text (not its HTML, which
/// would bring its remote and inline images along).
pub fn quote_html(text: &str, from: &str, date: &str) -> String {
    let (text, truncated) = super::cut(text, 20_000);
    let mut lines: Vec<String> = text.split('\n').map(|l| escape(l.strip_suffix('\r').unwrap_or(l))).collect();
    if truncated {
        lines.push("[…]".into());
    }
    format!(
        "<p>On {}, {} wrote:</p><blockquote style=\"margin:0 0 0 0.8ex;border-left:1px solid #ccc;padding-left:1ex\">{}</blockquote>",
        escape(date),
        escape(from),
        lines.join("<br>")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_loses_scripts_handlers_and_foreign_urls() {
        let dirty = r#"<p style="color:red" onclick="x()">Hi <b>Bob</b></p><script>alert(1)</script><style>body{}</style>
<a href="javascript:alert(1)">j</a><a href="https://example.com/x">w</a><img src="cid:logo@x"><img src="/api/inline/abc/1/x.png">
<iframe src="https://example.com"></iframe><form><input name="p"></form><font color="blue">f</font>"#;
        let clean = sanitize_html(dirty);
        for gone in ["script", "alert", "onclick", "<style", "javascript:", "cid:", "/api/inline", "iframe", "<form", "<input"] {
            assert!(!clean.contains(gone), "{gone} left in {clean}");
        }
        for kept in [r#"style="color:red""#, "<b>Bob</b>", "https://example.com/x", r#"<font color="blue">"#] {
            assert!(clean.contains(kept), "{kept} missing from {clean}");
        }
    }

    #[test]
    fn the_html_quote_is_escaped_text() {
        let q = quote_html("<b>x</b>\r\nline 2", "bob@example.com", "2026-11-02");
        assert!(q.contains("&lt;b&gt;x&lt;/b&gt;<br>line 2"), "{q}");
        assert!(q.starts_with("<p>On 2026-11-02, bob@example.com wrote:</p><blockquote"), "{q}");
    }
}
