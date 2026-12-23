use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rune::{El, GrowthSpec, ScrollSpec, TextEdit, Tx, col, icon, row, spacer, text};
use rune_kit::shell::Toolbar;
use rune_kit::{
    Badge, BadgeVariant, Button, ButtonVariant, CodeView, ControlSize, IconButton,
    IconButtonVariant, Kit, Markdown, Popover, ScrollBar, SegmentedControl, Select, SelectOption,
    Spinner, SplitAxis, SplitPane, TextInput, glyphs,
};
use rune_notify::Notification;

use super::{App, Dialog, history, icons, theme};
use crate::models::Project;
use crate::services::mail::{self, Attachment, Found, Message, Server, Summary, Wiring};

/// How often to look for servers that started or stopped.
const LOOK_AGAIN: Duration = Duration::from_secs(10);
/// More at once are announced together.
const ANNOUNCED: usize = 3;

pub struct Mail {
    /// `None` until the first look for a server has ended.
    found: Option<Found>,
    messages: Vec<Summary>,
    /// Every message seen so far, to tell which are new. `None` before the first list.
    known: Option<HashSet<String>>,
    /// The messages on screen, by position.
    rows: Vec<usize>,
    search: TextEdit,
    sender: Sender,
    opened: Option<Opened>,
    body: Body,
    links: Vec<Link>,
    split: f32,
    /// Whether the next look for servers is waiting for its time.
    waiting: bool,
    watching: bool,
}

/// Whose mail the list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Sender {
    Anyone,
    Project(i64),
    /// Addresses that no project, or more than one, sends from.
    Others,
}

struct Opened {
    id: String,
    /// `None` while it loads.
    message: Option<Arc<Message>>,
    markdown: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Body {
    Html,
    Text,
    Source,
}

/// How a project sends its mail, and as whom.
struct Link {
    project_id: i64,
    wiring: Option<Wiring>,
    sender: Option<String>,
}

impl Default for Mail {
    fn default() -> Self {
        Self {
            found: None,
            messages: Vec::new(),
            known: None,
            rows: Vec::new(),
            search: TextEdit::new(""),
            sender: Sender::Anyone,
            opened: None,
            body: Body::Html,
            links: Vec::new(),
            split: 0.36,
            waiting: false,
            watching: false,
        }
    }
}

impl Mail {
    pub fn unread(&self) -> usize {
        self.messages.iter().filter(|message| !message.read).count()
    }

    pub fn servers(&self) -> &[Server] {
        self.found.as_ref().map_or(&[], |found| &found.all)
    }

    fn server(&self) -> Option<&Server> {
        self.found.as_ref()?.active.as_ref()
    }

    /// How many of its calls are only waiting.
    pub fn watchers(&self) -> usize {
        usize::from(self.waiting) + usize::from(self.watching)
    }

    /// The project that sends as this address, when exactly one does. A shared default can't tell
    /// projects apart, and a wrong tag is worse than none.
    fn project_for(&self, address: &str) -> Option<i64> {
        let mut senders = self.links.iter().filter(|link| {
            link.sender
                .as_deref()
                .is_some_and(|sender| sender.eq_ignore_ascii_case(address))
        });
        let only = senders.next()?;

        senders.next().is_none().then_some(only.project_id)
    }

    fn refresh(&mut self) {
        self.rows = (0..self.messages.len())
            .filter(|index| {
                let message = &self.messages[*index];
                let project = self.project_for(&message.from.address);
                let from = match self.sender {
                    Sender::Anyone => true,
                    Sender::Project(id) => project == Some(id),
                    Sender::Others => project.is_none(),
                };

                from && message.matches(&self.search.text)
            })
            .collect();
    }

    /// Shows a new list and returns the unread messages that weren't in any before it.
    fn receive(&mut self, messages: Vec<Summary>) -> Vec<Summary> {
        let arrived = self.known.as_ref().map_or_else(Vec::new, |known| {
            messages
                .iter()
                .filter(|message| !message.read && !known.contains(&message.id))
                .cloned()
                .collect()
        });
        self.known
            .get_or_insert_default()
            .extend(messages.iter().map(|message| message.id.clone()));
        self.messages = messages;
        self.refresh();

        arrived
    }
}

impl App {
    /// Looks for a mail server now, and again every few seconds.
    pub fn find_mail(&mut self) {
        self.mail.waiting = false;
        self.bridge
            .latest("mail.find", mail::current(), |s, found| {
                match found {
                    Ok(found) => s.found_mail(found),
                    Err(error) => tracing::error!(%error, "Looking for a mail server failed"),
                }
                s.mail.waiting = true;
                let wait = async { tokio::time::sleep(LOOK_AGAIN).await };
                s.bridge.latest("mail.find", wait, |s, ()| s.find_mail());
            });
    }

    fn found_mail(&mut self, found: Found) {
        let changed = self.mail.server() != found.active.as_ref();
        self.mail.found = Some(found);
        if !changed {
            return;
        }

        self.mail.messages.clear();
        self.mail.rows.clear();
        self.mail.known = None;
        self.mail.opened = None;
        self.mail.watching = false;
        self.bridge.cancel("mail.watch");
        self.bridge.cancel("mail.list");
        self.bridge.cancel("mail.open");
        self.check_wiring();
        if let Some(server) = self.mail.server().cloned() {
            self.list_mail();
            self.mail.watching = true;
            let emitter = self.bridge.emitter();
            let watch = mail::watch(server, move || emitter.emit(App::list_mail));
            self.bridge.latest("mail.watch", watch, |_, ()| {});
        }
    }

    fn list_mail(&mut self) {
        let Some(server) = self.mail.server().cloned() else {
            return;
        };
        let list = async move { server.messages().await };
        self.bridge
            .latest("mail.list", list, |s, messages| match messages {
                Ok(messages) => {
                    let arrived = s.mail.receive(messages);
                    s.announce(&arrived);
                }
                // The next look for servers notices when this one has stopped...
                Err(error) => tracing::warn!(%error, "The inbox didn't load"),
            });
    }

    fn announce(&self, arrived: &[Summary]) {
        if !self.settings.notify_mail {
            return;
        }
        if arrived.len() > ANNOUNCED {
            let notification = Notification::new("mail", format!("{} new messages", arrived.len()));
            return self.post(notification);
        }
        for message in arrived {
            self.post(
                Notification::new(format!("mail-{}", message.id), subject(&message.subject))
                    .body(format!("From {}", message.from.short()))
                    .info("message", message.id.clone()),
            );
        }
    }

    pub fn open_message(&mut self, id: String) {
        let Some(server) = self.mail.server().cloned() else {
            return;
        };
        self.mail.opened = Some(Opened {
            id: id.clone(),
            message: None,
            markdown: String::new(),
        });
        if let Some(summary) = self
            .mail
            .messages
            .iter_mut()
            .find(|message| message.id == id)
        {
            summary.read = true;
        }

        let load = {
            let (server, id) = (server.clone(), id.clone());
            async move {
                let message = server.message(&id).await?;
                // A newsletter's HTML can take a moment...
                let html = message.html.clone().unwrap_or_default();
                let markdown = laravel::task::spawn_blocking(move || mail::markdown(&html)).await?;
                Ok::<_, laravel::Error>((message, markdown))
            }
        };
        self.bridge
            .latest("mail.open", load, move |s, loaded| match loaded {
                Ok((message, markdown)) => {
                    s.mail.body = if message.html.is_some() {
                        Body::Html
                    } else {
                        Body::Text
                    };
                    s.mail.opened = Some(Opened {
                        id,
                        message: Some(Arc::new(message)),
                        markdown,
                    });
                }
                Err(error) => {
                    s.mail.opened = None;
                    s.fail("The message didn't open", error);
                }
            });

        let id = self
            .mail
            .opened
            .as_ref()
            .map(|opened| opened.id.clone())
            .unwrap_or_default();
        self.bridge
            .call(async move { server.mark_read(&id).await }, |_, marked| {
                if let Err(error) = marked {
                    tracing::warn!(%error, "The message wasn't marked as read");
                }
            });
    }

    pub fn delete_mail(&mut self) {
        let Some(server) = self.mail.server().cloned() else {
            return;
        };
        self.mail.opened = None;
        self.bridge
            .call(async move { server.delete_all().await }, |s, deleted| {
                if let Err(error) = deleted {
                    s.fail("The mail wasn't deleted", error);
                }
                s.list_mail();
            });
    }

    /// Reads every project's `.env` for how it sends mail.
    pub fn check_wiring(&mut self) {
        let projects = self.projects.clone();
        let server = self.mail.server().cloned();
        let check = async move {
            laravel::task::spawn_blocking(move || -> Vec<Link> {
                projects
                    .iter()
                    .map(|project| Link {
                        project_id: project.id,
                        wiring: server.as_ref().map(|server| mail::wiring(project, server)),
                        sender: mail::sender(project),
                    })
                    .collect()
            })
            .await
        };
        self.bridge.latest("mail.wiring", check, |s, links| {
            s.mail.links = links.unwrap_or_default();
            s.mail.refresh();
        });
    }

    fn connect_project(&mut self, id: i64) {
        let (Some(project), Some(server)) = (self.project(id), self.mail.server()) else {
            return;
        };
        match mail::connect(project, server) {
            Ok(_) => {
                let name = project.name.clone();
                self.tell(
                    &format!("{name} sends its mail here now"),
                    "Restart it if it's running.",
                );
                self.check_wiring();
            }
            Err(error) => self.fail("The .env file wasn't changed", error),
        }
    }

    /// Opens the message as a page, which shows the layout that the window can't.
    fn open_in_browser(&mut self, tx: &mut Tx) {
        let message = self
            .mail
            .opened
            .as_ref()
            .and_then(|opened| opened.message.as_ref());
        let Some(page) = message.and_then(|message| mail::browser_page(message)) else {
            return;
        };
        let file = self
            .bridge
            .backend()
            .app()
            .config()
            .app
            .storage_path("app")
            .join("message.html");
        let opened = std::fs::write(&file, page)
            .map_err(|error| error.to_string())
            .and_then(|()| tx.open_path(&file).map_err(|error| error.to_string()));
        if let Err(error) = opened {
            self.fail("The browser didn't open", error);
        }
    }
}

fn subject(subject: &str) -> String {
    if subject.trim().is_empty() {
        "(no subject)".to_owned()
    } else {
        subject.to_owned()
    }
}

pub fn toolbar(s: &App, k: &Kit, layer: &mut Vec<El>) -> Toolbar {
    let toolbar = Toolbar::new().title("Mail");
    if s.mail.server().is_none() {
        return toolbar;
    }

    toolbar.trailing(connections(s, k, layer)).trailing(
        IconButton::new(&icons::TRASH)
            .variant(IconButtonVariant::GhostMuted)
            .label("Delete all mail…")
            .disabled(s.mail.messages.is_empty())
            .on_press(|s: &mut App| s.dialog = Some(Dialog::DeleteMail))
            .build(k)
            .key("delete-mail"),
    )
}

/// Which projects send their mail to this server.
fn connections(s: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    let trigger = IconButton::new(&icons::PLUG)
        .variant(IconButtonVariant::GhostMuted)
        .label("Project connections")
        .on_press(|s: &mut App| {
            s.toggle_open("connections");
            s.check_wiring();
        })
        .build(k)
        .key("connections-button");
    let server = s.mail.server().map_or_else(String::new, |server| {
        format!(
            "{} at {}, which receives mail on {}:{}.",
            server.kind.label(),
            server.url,
            server.smtp_host,
            server.smtp_port
        )
    });
    let list = s
        .mail
        .links
        .iter()
        .fold(col().w_full().gap(8.0), |list, link| {
            match s.project(link.project_id) {
                Some(project) => list.child(connection(k, project, link.wiring.as_ref())),
                None => list,
            }
        });

    Popover::new("connections")
        .trigger(trigger)
        .title("Project connections")
        .width(400.0)
        .child(theme::muted(k, server).wrap())
        .child(
            col()
                .w_full()
                .max_h(320.0)
                .scroll(ScrollSpec::default())
                .child(list)
                .scroll_bar(k),
        )
        .open(s.open == Some("connections"))
        .on_close(|s: &mut App| s.open = None)
        .build(k, layer)
}

fn connection(k: &Kit, project: &Project, wiring: Option<&Wiring>) -> El {
    let id = project.id;
    let (state, can_connect) = match wiring {
        Some(Wiring::Connected) => ("Connected".to_owned(), false),
        Some(Wiring::Elsewhere(to)) => (format!("Sends to {to}"), true),
        Some(Wiring::NoSmtp) => ("Needs a mailer that sends over SMTP".to_owned(), false),
        Some(Wiring::NoEnv) => ("Has no .env file".to_owned(), false),
        None => ("Checking…".to_owned(), false),
    };
    let mut line = row()
        .key(format!("connection-{id}"))
        .w_full()
        .gap(10.0)
        .center_y()
        .child(theme::language_badge(project.language))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(project.name.clone())
                        .font(k.ty.small_medium)
                        .color(k.c.text_base)
                        .truncate(),
                )
                .child(theme::muted(k, state).truncate()),
        );
    if wiring == Some(&Wiring::Connected) {
        line = line.child(icon(&glyphs::CHECK, 16.0).color(k.c.success.icon));
    } else if can_connect {
        line = line.child(
            Button::new("Connect")
                .control_size(ControlSize::Small)
                .on_press(move |s: &mut App| s.connect_project(id))
                .build(k)
                .key("connect")
                .help("Changes MAIL_MAILER, MAIL_HOST and MAIL_PORT in the project's .env"),
        );
    }

    line
}

pub fn view(s: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    let Some(found) = &s.mail.found else {
        return col()
            .w_full()
            .h_full()
            .center()
            .child(Spinner::new().build(k));
    };
    if found.active.is_none() {
        return no_server(k);
    }

    let list = col()
        .key("mail-list-pane")
        .w_full()
        .h_full()
        .child(filters(s, k, layer))
        .child(list(s, k));

    SplitPane::new(SplitAxis::Horizontal, s.mail.split, list, message(s, k))
        .key("mail-split")
        .min_sizes(240.0, 280.0)
        .label("Resize the list and the message")
        .on_change(|s: &mut App, split| s.mail.split = split)
        .on_double_press(|s: &mut App| s.mail.split = 0.36)
        .build(k)
}

fn no_server(k: &Kit) -> El {
    let settings = Button::new("Mail settings…")
        .on_press(App::open_settings)
        .build(k)
        .key("mail-settings");

    col().w_full().h_full().child(theme::blank(
        k,
        &icons::MAIL,
        "No mail server is running",
        "Start smtp4dev, Mailpit or MailHog and its mail shows up here. Nexus can also download and run Mailpit for you.",
        [settings],
    ))
}

fn filters(s: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    let mut search = TextInput::new(&s.mail.search)
        .width(None)
        .placeholder("Search mail")
        .leading_icon(&glyphs::SEARCH)
        .on_edit(|s: &mut App| &mut s.mail.search)
        .on_change(|s: &mut App, _| s.mail.refresh());
    if !s.mail.search.text.is_empty() {
        search = search.clear_button();
    }
    let search = search.build(k).key("mail-search");
    let mut bar = row()
        .key("mail-filters")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
        .child(col().grow(1.0).min_w(0.0).child(search));

    if !s.projects.is_empty() {
        let mut options = vec![SelectOption::new("all", "Everyone")];
        options.extend(
            s.projects
                .iter()
                .map(|project| SelectOption::new(project.id.to_string(), project.name.clone())),
        );
        options.push(SelectOption::new("others", "Other senders"));
        let current = match s.mail.sender {
            Sender::Anyone => "all".to_owned(),
            Sender::Others => "others".to_owned(),
            Sender::Project(id) => id.to_string(),
        };
        bar = bar.child(
            Select::options("mail-sender", options)
                .label("Sender")
                .current(Some(&current))
                .open(s.open == Some("mail-sender"))
                .on_toggle(|s: &mut App| s.toggle_open("mail-sender"))
                .on_close(|s: &mut App| s.open = None)
                .on_choose(|s: &mut App, choice, _: &mut Tx| {
                    s.open = None;
                    s.mail.sender = match choice {
                        "all" => Sender::Anyone,
                        "others" => Sender::Others,
                        id => id.parse().map_or(Sender::Anyone, Sender::Project),
                    };
                    s.mail.refresh();
                })
                .build(k, layer),
        );
    }

    bar
}

fn list(s: &App, k: &Kit) -> El {
    if s.mail.rows.is_empty() {
        let (title, hint) = if s.mail.messages.is_empty() {
            (
                "No mail yet",
                "Messages appear here as your apps send them.",
            )
        } else {
            ("No messages match", "Try another search or sender.")
        };
        return theme::blank(k, &icons::MAIL, title, hint, []);
    }

    let kit = k.clone();
    let names: HashMap<i64, String> = s
        .projects
        .iter()
        .map(|project| (project.id, project.name.clone()))
        .collect();
    let rows = col()
        .key("mail-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            s.mail.rows.len(),
            58.0,
            |s: &App, i| Cow::Borrowed(s.mail.messages[s.mail.rows[i]].id.as_str()),
            move |s: &App, i| summary(s, &kit, &s.mail.messages[s.mail.rows[i]], &names),
        );

    col()
        .key("mail-list")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(rows)
        .scroll_bar(k)
}

fn summary(s: &App, k: &Kit, message: &Summary, names: &HashMap<i64, String>) -> El {
    let id = message.id.clone();
    let selected = s.mail.opened.as_ref().is_some_and(|opened| opened.id == id);
    let project = s
        .mail
        .project_for(&message.from.address)
        .and_then(|id| names.get(&id));
    let weight = if message.read {
        k.ty.small
    } else {
        k.ty.small_medium
    };

    let mut first = row().w_full().gap(8.0).center_y().child(
        text(message.from.short().to_owned())
            .font(weight)
            .color(k.c.text_base)
            .grow(1.0)
            .min_w(0.0)
            .truncate(),
    );
    if let Some(name) = project {
        first = first.child(
            Badge::new(name.clone())
                .variant(BadgeVariant::Subtle)
                .build(k)
                .max_w(120.0),
        );
    }
    if let Some(date) = message.date {
        first = first.child(theme::muted(k, history::when(date)));
    }
    let dot = if message.read {
        rune::Color::TRANSPARENT
    } else {
        k.c.info.icon
    };
    let mut line = row()
        .w_full()
        .h(58.0)
        .px(12.0)
        .gap(10.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
        .role("button")
        .label(format!(
            "{}{} from {}",
            if message.read { "" } else { "Unread: " },
            subject(&message.subject),
            message.from.short()
        ))
        .focusable(true)
        .hover(k.c.hover)
        .on_press(move |s: &mut App| s.open_message(id.clone()))
        .child(rune::el().size(6.0, 6.0).radius(3.0).fill(dot))
        .child(
            col().grow(1.0).min_w(0.0).gap(3.0).child(first).child(
                text(subject(&message.subject))
                    .font(weight)
                    .color(if message.read {
                        k.c.text_muted
                    } else {
                        k.c.text_base
                    })
                    .w_full()
                    .truncate(),
            ),
        );
    if selected {
        line = line.fill(k.c.pressed);
    }

    line
}

fn message(s: &App, k: &Kit) -> El {
    let Some(opened) = &s.mail.opened else {
        return col().w_full().h_full().child(theme::blank(
            k,
            &icons::MAIL,
            "Choose a message",
            "Its text, source and attachments appear here.",
            [],
        ));
    };
    let Some(message) = &opened.message else {
        return col()
            .w_full()
            .h_full()
            .center()
            .child(Spinner::new().build(k));
    };

    let body = match s.mail.body {
        Body::Html if message.html.is_some() => page(
            k,
            Markdown::new(opened.markdown.clone())
                .selectable(true)
                .on_link_tx(|s: &mut App, url, tx: &mut Tx| {
                    // A message can carry any scheme, and some start programs...
                    if !["http://", "https://", "mailto:"]
                        .iter()
                        .any(|safe| url.starts_with(safe))
                    {
                        s.fail("Nexus doesn't open links like this", url);
                    } else if let Err(error) = tx.open_url(url) {
                        s.fail("The link didn't open", error);
                    }
                })
                .build(k),
        ),
        Body::Html | Body::Text => page(
            k,
            text(
                message
                    .text
                    .clone()
                    .unwrap_or_else(|| "This message has no text part.".into()),
            )
            .font(k.ty.body)
            .color(k.c.text_base)
            .w_full()
            .wrap_anywhere()
            .selectable(true),
        ),
        Body::Source => CodeView::new(&message.source)
            .key("mail-source")
            .label("Message source")
            .style(theme::CODE_SMALL)
            .line_numbers(false)
            .selectable(true)
            .wrap(true)
            .plain()
            .scroll_bar(true)
            .build(k)
            .grow(1.0)
            .min_h(0.0),
    };

    col()
        // A new message starts at its top...
        .key(format!("message-{}", opened.id))
        .w_full()
        .h_full()
        .child(headers(s, k, message))
        .child(body)
}

fn page(k: &Kit, content: El) -> El {
    col()
        .key("message-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(col().w_full().padding(16.0).child(content))
        .scroll_bar(k)
}

fn headers(s: &App, k: &Kit, message: &Arc<Message>) -> El {
    let bodies: Vec<(&str, Body)> = [
        ("HTML", Body::Html, message.html.is_some()),
        (
            "Text",
            Body::Text,
            message.text.is_some() || message.html.is_none(),
        ),
        ("Source", Body::Source, true),
    ]
    .into_iter()
    .filter_map(|(label, body, there)| there.then_some((label, body)))
    .collect();
    let labels: Vec<&str> = bodies.iter().map(|(label, _)| *label).collect();
    let selected = bodies.iter().position(|(_, body)| *body == s.mail.body);
    let views = SegmentedControl::new(&labels, selected)
        .key("mail-body")
        .label("Message views")
        .as_tabs()
        .fit()
        .on_pick(move |s: &mut App, picked, _| {
            if let Some((_, body)) = bodies.get(picked) {
                s.mail.body = *body;
            }
        })
        .build(k);

    let people = |people: &[mail::Person]| {
        people
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut facts = vec![
        ("From", message.from.to_string()),
        ("To", people(&message.to)),
    ];
    if !message.cc.is_empty() {
        facts.push(("Cc", people(&message.cc)));
    }
    let facts = facts
        .into_iter()
        .fold(col().w_full().gap(3.0), |facts, (name, value)| {
            facts.child(
                row()
                    .w_full()
                    .gap(8.0)
                    .items_start()
                    .child(theme::muted(k, name).w(36.0))
                    .child(
                        text(value)
                            .font(k.ty.small)
                            .color(k.c.text_base)
                            .grow(1.0)
                            .min_w(0.0)
                            .wrap_anywhere()
                            .selectable(true),
                    ),
            )
        });

    let mut title = row().w_full().gap(12.0).items_start().child(
        text(subject(&message.subject))
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .role("heading")
            .level(2)
            .grow(1.0)
            .min_w(0.0)
            .wrap()
            .selectable(true),
    );
    if let Some(date) = message.date {
        title = title.child(theme::muted(k, history::when(date)));
    }
    let mut bar = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(views)
        .child(spacer());
    if message.html.is_some() {
        bar = bar.child(
            Button::new("Open in browser")
                .variant(ButtonVariant::GhostMuted)
                .control_size(ControlSize::Small)
                .leading_with(|color| icon(&icons::EXTERNAL, 14.0).color(color))
                .on_press(App::open_in_browser)
                .build(k)
                .key("open-in-browser"),
        );
    }

    let mut block = col()
        .key("message-headers")
        .w_full()
        .px(16.0)
        .py(12.0)
        .gap(10.0)
        .border_sides([0.0, 0.0, 1.0, 0.0], k.c.border_muted)
        .child(title)
        .child(facts);
    if !message.attachments.is_empty() {
        let files = (0..message.attachments.len())
            .fold(row().w_full().flex_wrap().gap(6.0), |files, index| {
                files.child(attachment(k, message, index))
            });
        block = block.child(files);
    }

    block.child(bar)
}

fn attachment(k: &Kit, message: &Arc<Message>, index: usize) -> El {
    let file: &Attachment = &message.attachments[index];
    let label = format!("{} · {}", file_name(&file.name), size(file.bytes.len()));
    let message = Arc::clone(message);

    Button::new(label)
        .control_size(ControlSize::Small)
        .leading_with(|color| icon(&glyphs::FILE, 14.0).color(color))
        .on_press(move |s: &mut App, tx: &mut Tx| {
            let file = &message.attachments[index];
            s.save_as(file_name(&file.name), file.bytes.clone(), tx);
        })
        .build(k)
        .key(format!("attachment-{index}"))
        .help("Save the attachment…")
}

/// The last part of a name that a sender chose, so it can't point at another folder.
fn file_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();

    match Path::new(last).file_name() {
        Some(name) => name.to_string_lossy().into_owned(),
        None => "attachment".to_owned(),
    }
}

fn size(bytes: usize) -> String {
    let bytes = bytes as f64;

    if bytes < 1024.0 {
        format!("{bytes} B")
    } else if bytes < 1024.0 * 1024.0 {
        format!("{:.1} KB", bytes / 1024.0)
    } else {
        format!("{:.1} MB", bytes / 1024.0 / 1024.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::mail::Person;

    fn summary(id: &str, from: &str, read: bool) -> Summary {
        Summary {
            id: id.into(),
            subject: format!("Subject {id}"),
            from: Person {
                name: String::new(),
                address: from.into(),
            },
            to: Vec::new(),
            date: None,
            read,
        }
    }

    fn link(project_id: i64, sender: &str) -> Link {
        Link {
            project_id,
            wiring: None,
            sender: Some(sender.into()),
        }
    }

    fn ids(messages: &[Summary]) -> Vec<&str> {
        messages.iter().map(|message| message.id.as_str()).collect()
    }

    #[test]
    fn only_unread_messages_after_the_first_list_are_new() {
        let mut mail = Mail::default();
        assert!(mail.receive(vec![summary("1", "a@x", false)]).is_empty());

        let arrived = mail.receive(vec![
            summary("3", "a@x", true),
            summary("2", "a@x", false),
            summary("1", "a@x", false),
        ]);
        assert_eq!(ids(&arrived), ["2"]);
        assert_eq!(mail.unread(), 2);
        assert!(mail.receive(vec![summary("2", "a@x", false)]).is_empty());
    }

    #[test]
    fn a_shared_address_belongs_to_no_project() {
        let mail = Mail {
            links: vec![
                link(1, "shop@x"),
                link(2, "hello@example.com"),
                link(3, "hello@example.com"),
            ],
            ..Mail::default()
        };

        assert_eq!(mail.project_for("Shop@X"), Some(1));
        assert_eq!(mail.project_for("hello@example.com"), None);
        assert_eq!(mail.project_for("nobody@x"), None);
    }

    #[test]
    fn the_sender_filter_and_the_search_narrow_the_list() {
        let mut mail = Mail {
            links: vec![link(1, "shop@x")],
            ..Mail::default()
        };
        mail.receive(vec![
            summary("1", "shop@x", true),
            summary("2", "else@x", true),
        ]);
        assert_eq!(mail.rows, [0, 1]);

        mail.sender = Sender::Project(1);
        mail.refresh();
        assert_eq!(mail.rows, [0]);

        mail.sender = Sender::Others;
        mail.refresh();
        assert_eq!(mail.rows, [1]);

        mail.sender = Sender::Anyone;
        mail.search = TextEdit::new("subject 1");
        mail.refresh();
        assert_eq!(mail.rows, [0]);
    }

    #[test]
    fn attachment_names_lose_their_folders() {
        assert_eq!(file_name("../../.ssh/config"), "config");
        assert_eq!(file_name(r"C:\Windows\evil.dll"), "evil.dll");
        assert_eq!(file_name(".."), "attachment");
        assert_eq!(file_name(""), "attachment");
    }
}
