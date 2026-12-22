//! Showing HTML mail without a browser engine.
//!
//! The window shows the message's structure as Markdown. For the real layout, the message opens in
//! the user's browser as a page that can't run scripts.

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use htmd::HtmlToMarkdown;
use htmd::element_handler::{Context, Element, Handlers};

use super::Message;

/// The readable parts of a message's HTML.
pub fn markdown(html: &str) -> String {
    let converter = HtmlToMarkdown::builder()
        .skip_tags(vec!["head", "script", "style", "title", "svg"])
        // Mail lays out its pages with tables, which as Markdown tables would be unreadable...
        .add_handler(
            vec!["table", "tbody", "thead", "tfoot", "tr", "td", "th"],
            |handlers: &dyn Handlers, element: &Element| {
                let content = handlers.walk_children_content(element.node, Context::BLOCK);
                Some(format!("\n\n{}\n\n", content.trim()).into())
            },
        )
        // The window doesn't fetch images: opening a message would tell its sender...
        .add_handler(vec!["img"], |_: &dyn Handlers, element: &Element| {
            Some(
                element
                    .node
                    .attr("alt")
                    .map(|alt| alt.trim().to_owned())
                    .unwrap_or_default()
                    .into(),
            )
        })
        .build();
    let text = converter.convert(html).unwrap_or_default();

    // Layout cells leave runs of blank lines, and preheaders are padded with invisible characters...
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines().map(str::trim_end) {
        let blank = line.chars().all(|c| {
            c.is_whitespace()
                || ('\u{200b}'..='\u{200f}').contains(&c)
                || c == '\u{34f}'
                || c == '\u{ad}'
        });
        match (blank, lines.last()) {
            (true, None | Some(&"")) => {}
            (true, _) => lines.push(""),
            (false, _) => lines.push(line),
        }
    }

    lines.join("\n").trim().to_owned()
}

/// The message as a web page that runs nothing, with the images it carries inside it.
pub fn browser_page(message: &Message) -> Option<String> {
    const POLICY: &str = "<meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; \
        img-src data: https: http:; style-src 'unsafe-inline' https:; font-src https: data:; form-action 'none'; base-uri 'none'\">";

    let mut html = message.html.clone()?;
    for attachment in &message.attachments {
        if let Some(id) = &attachment.content_id
            && attachment.content_type.starts_with("image/")
        {
            let data = format!(
                "data:{};base64,{}",
                attachment.content_type,
                BASE64_STANDARD.encode(&attachment.bytes)
            );
            html = html.replace(&format!("cid:{id}"), &data);
        }
    }

    // A policy only counts for what comes after it. One before the doctype would turn on quirks
    // mode, so the page starts with its own...
    let html = html.trim_start();
    let rest = match html.get(..9) {
        Some(start) if start.eq_ignore_ascii_case("<!doctype") => {
            html.split_once('>').map_or("", |(_, rest)| rest)
        }
        _ => html,
    };

    Some(format!("<!doctype html>{POLICY}{rest}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::mail::Attachment;

    #[test]
    fn a_layout_of_tables_reads_as_text() {
        let html = "<html><head><title>x</title><style>p{}</style></head><body><table><tr><td>\
            <h1>Reset your password</h1></td></tr><tr><td><p>Click <a href=\"https://example.com/r\">here</a>.</p>\
            <img src=\"https://example.com/pixel.gif\"><img alt=\"Logo\" src=\"x\"></td></tr></table></body></html>";

        assert_eq!(
            markdown(html),
            "# Reset your password\n\nClick [here](https://example.com/r).\n\nLogo"
        );
    }

    #[test]
    fn the_browser_page_blocks_scripts_before_anything_can_run() {
        let message = Message {
            html: Some("<!DOCTYPE html><script>x()</script><img src=\"cid:logo\">".into()),
            attachments: vec![Attachment {
                name: "l.png".into(),
                content_type: "image/png".into(),
                bytes: vec![1, 2, 3],
                content_id: Some("logo".into()),
            }],
            ..Message::default()
        };

        let page = browser_page(&message).unwrap();

        assert!(page.starts_with("<!doctype html><meta"));
        assert!(page.find("default-src 'none'").unwrap() < page.find("<script>").unwrap());
        assert!(page.contains("src=\"data:image/png;base64,AQID\""));
        assert_eq!(browser_page(&Message::default()), None);
    }
}
