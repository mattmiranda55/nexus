use std::fmt;
use std::mem::discriminant;

use laravel::time::Timestamp;
use mail_parser::{AddressList, MessageParser, MessagePart, PartKind};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Person {
    pub name: String,
    pub address: String,
}

impl Person {
    /// The name, or the address when there's none.
    pub fn short(&self) -> &str {
        if self.name.is_empty() {
            &self.address
        } else {
            &self.name
        }
    }
}

impl fmt::Display for Person {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.name.is_empty() {
            f.write_str(&self.address)
        } else {
            write!(f, "{} <{}>", self.name, self.address)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Message {
    pub subject: String,
    pub from: Person,
    pub to: Vec<Person>,
    pub cc: Vec<Person>,
    pub date: Option<Timestamp>,
    /// The parts it was sent with. Neither is made up from the other.
    pub html: Option<String>,
    pub text: Option<String>,
    pub attachments: Vec<Attachment>,
    pub source: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    pub name: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
    /// What the HTML refers to it by, for an image inside the message.
    pub content_id: Option<String>,
}

pub fn parse(source: &[u8]) -> Message {
    let text = String::from_utf8_lossy(source).into_owned();
    let Some(message) = MessageParser::default().parse(source) else {
        return Message {
            source: text,
            ..Message::default()
        };
    };

    Message {
        subject: message.subject().unwrap_or_default().to_owned(),
        from: list(message.from()).into_iter().next().unwrap_or_default(),
        to: list(message.to()),
        cc: list(message.cc()),
        date: message
            .date()
            .and_then(|date| Timestamp::from_second(date.to_timestamp()).ok()),
        html: body(message.html_body(), PartKind::Html),
        text: body(message.text_body(), PartKind::Text),
        attachments: message
            .attachments()
            .map(|part| Attachment {
                name: part.attachment_name().unwrap_or("unnamed").to_owned(),
                content_type: part.content_type().map_or_else(
                    || "application/octet-stream".to_owned(),
                    |kind| match kind.subtype() {
                        Some(subtype) => format!("{}/{subtype}", kind.ctype()),
                        None => kind.ctype().to_owned(),
                    },
                ),
                bytes: part.decoded().into_owned(),
                content_id: part
                    .content_id()
                    .map(|id| id.trim_matches(['<', '>']).to_owned()),
            })
            .collect(),
        source: text,
    }
}

/// The parser also offers a plain part as HTML and the other way around, which would hide what a
/// message was really sent with.
fn body<'m>(parts: impl Iterator<Item = MessagePart<'m>>, kind: PartKind<'m>) -> Option<String> {
    let text: Vec<_> = parts
        .filter(|part| discriminant(&part.kind()) == discriminant(&kind))
        .filter_map(|part| part.text())
        .collect();
    let text = text.join("\n");

    (!text.trim().is_empty()).then_some(text)
}

fn list(addresses: Option<AddressList<'_>>) -> Vec<Person> {
    addresses
        .into_iter()
        .flat_map(|addresses| addresses.mailboxes().collect::<Vec<_>>())
        .map(|mailbox| Person {
            name: mailbox.name().unwrap_or_default().to_owned(),
            address: mailbox.address().unwrap_or_default().to_owned(),
        })
        .collect()
}

/// The people in an address header.
pub fn people(header: &str) -> Vec<Person> {
    parse(format!("To: {}\r\n\r\n", header.replace(['\r', '\n'], " ")).as_bytes()).to
}

#[cfg(test)]
mod tests {
    use super::*;

    fn person(name: &str, address: &str) -> Person {
        Person {
            name: name.into(),
            address: address.into(),
        }
    }

    #[test]
    fn a_message_with_both_bodies_and_an_attachment() {
        let source = "From: =?utf-8?Q?Caf=C3=A9?= <shop@example.com>\r\n\
            To: Ann <ann@example.com>, bo@example.com\r\n\
            Subject: =?utf-8?B?w4lj?=\r\n\
            Date: Tue, 22 Dec 2026 10:00:00 +0100\r\n\
            Content-Type: multipart/mixed; boundary=m\r\n\r\n\
            --m\r\nContent-Type: multipart/alternative; boundary=a\r\n\r\n\
            --a\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nHi =E2=9C=93\r\n\
            --a\r\nContent-Type: text/html\r\n\r\n<p>Hi</p>\r\n--a--\r\n\
            --m\r\nContent-Type: text/csv; name=\"a.csv\"\r\nContent-Disposition: attachment; filename=\"a.csv\"\r\n\r\n1,2\r\n--m--\r\n";

        let message = parse(source.as_bytes());

        assert_eq!(message.subject, "Éc");
        assert_eq!(message.from, person("Café", "shop@example.com"));
        assert_eq!(
            message.to,
            [
                person("Ann", "ann@example.com"),
                person("", "bo@example.com")
            ]
        );
        assert_eq!(message.date.unwrap().to_string(), "2026-12-22T09:00:00Z");
        assert_eq!(message.text.as_deref().map(str::trim), Some("Hi ✓"));
        assert_eq!(message.html.as_deref().map(str::trim), Some("<p>Hi</p>"));
        let [attachment] = message.attachments.as_slice() else {
            panic!("{:?}", message.attachments)
        };
        assert_eq!(
            (attachment.name.as_str(), attachment.content_type.as_str()),
            ("a.csv", "text/csv")
        );
        assert_eq!(attachment.bytes, b"1,2");
    }

    #[test]
    fn a_body_that_was_not_sent_is_not_made_up() {
        let html = parse(b"Subject: a\r\nContent-Type: text/html\r\n\r\n<b>x</b>");
        assert_eq!((html.text, html.html.as_deref()), (None, Some("<b>x</b>")));

        let text = parse(b"Subject: a\r\n\r\nplain");
        assert_eq!((text.text.as_deref(), text.html), (Some("plain"), None));
    }

    #[test]
    fn address_lists_split_on_the_right_commas() {
        assert_eq!(
            people("\"Doe, Jo\" <jo@example.com>, a@example.com"),
            [
                person("Doe, Jo", "jo@example.com"),
                person("", "a@example.com")
            ]
        );
        assert!(people("").is_empty());
    }
}
