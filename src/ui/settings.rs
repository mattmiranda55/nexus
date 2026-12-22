use std::time::Duration;

use rune::{El, TextEdit, Tx, col, icon, row, spacer, text};
use rune_kit::{
    Button, ButtonVariant, Field, Kit, Progress, SegmentedControl, Select, SelectAppearance,
    SelectOption, Switch, TextInput,
};

use super::{App, Dialog, icons, theme};
use crate::models::{Editor, MailpitMode, Setting, Theme};
use crate::services::mail::{self, mailpit};

const STORE_AFTER: Duration = Duration::from_millis(500);
const THEMES: [(&str, Theme); 3] = [
    ("System", Theme::System),
    ("Light", Theme::Light),
    ("Dark", Theme::Dark),
];
const MODES: [(&str, MailpitMode); 3] = [
    ("Off", MailpitMode::Off),
    ("While Nexus is open", MailpitMode::Nexus),
    ("At login", MailpitMode::Login),
];

/// What Settings needs beyond the settings themselves, which apply as they're changed.
pub struct Form {
    php_path: TextEdit,
    mail_url: TextEdit,
    mailpit: Mailpit,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mailpit {
    Absent,
    Downloading(f32),
    Installed,
    /// Changing its mode or deleting it.
    Busy,
}

impl Form {
    pub fn new(settings: &Setting) -> Self {
        Self {
            php_path: TextEdit::new(settings.php_path.clone().unwrap_or_default()),
            mail_url: TextEdit::new(settings.mail_url.clone().unwrap_or_default()),
            mailpit: Mailpit::Absent,
        }
    }
}

fn filled(edit: &TextEdit) -> Option<String> {
    let text = edit.text.trim();

    (!text.is_empty()).then(|| text.to_owned())
}

impl App {
    pub fn open_settings(&mut self) {
        if !matches!(self.form.mailpit, Mailpit::Downloading(_) | Mailpit::Busy) {
            self.form = Form::new(&self.settings);
            self.look_for_mailpit();
        }
        self.dialog = Some(Dialog::Settings);
    }

    /// `installed` reads the backend's configuration, so it runs there.
    fn look_for_mailpit(&mut self) {
        let installed = async { mailpit::installed().is_some() };
        self.bridge.call(installed, |s, installed| {
            s.form.mailpit = if installed {
                Mailpit::Installed
            } else {
                Mailpit::Absent
            };
        });
    }

    fn paths_changed(&mut self) {
        self.settings.php_path = filled(&self.form.php_path);
        self.settings.mail_url = filled(&self.form.mail_url);
        // Halfway through typing, neither is worth trying...
        let settings = self.settings.clone();
        self.bridge.debounce(
            "settings",
            STORE_AFTER,
            settings.store(),
            |s, saved| match saved {
                Ok(()) => s.find_mail(),
                Err(error) => s.fail("The settings weren't saved", error),
            },
        );
    }

    fn download_mailpit(&mut self) {
        self.form.mailpit = Mailpit::Downloading(0.0);
        let emitter = self.bridge.emitter();
        let download = async move {
            mailpit::download(move |part| {
                emitter.emit(move |s| {
                    if let Mailpit::Downloading(shown) = &mut s.form.mailpit {
                        *shown = part;
                    }
                });
            })
            .await
        };
        self.bridge
            .call(download, |s, downloaded| match downloaded {
                Ok(()) => {
                    s.form.mailpit = Mailpit::Installed;
                    s.set_mailpit_mode(MailpitMode::Nexus);
                }
                Err(error) => {
                    s.form.mailpit = Mailpit::Absent;
                    s.fail("Mailpit didn't download", error);
                }
            });
    }

    fn set_mailpit_mode(&mut self, mode: MailpitMode) {
        self.form.mailpit = Mailpit::Busy;
        self.bridge.call(mailpit::set_mode(mode), move |s, set| {
            match set {
                Ok(()) => s.settings.mailpit_mode = mode,
                Err(error) => s.fail("Mailpit wasn't changed", error),
            }
            s.look_for_mailpit();
            s.find_mail();
        });
    }

    fn remove_mailpit(&mut self) {
        self.form.mailpit = Mailpit::Busy;
        self.bridge.call(mailpit::remove(), |s, removed| {
            match removed {
                Ok(()) => s.settings.mailpit_mode = MailpitMode::Off,
                Err(error) => s.fail("Mailpit wasn't removed", error),
            }
            s.look_for_mailpit();
            s.find_mail();
        });
    }

    /// Prefers the server with this key, or none in particular.
    fn pin_mail_server(&mut self, key: &str) {
        let server = self
            .mail
            .servers()
            .iter()
            .find(|server| server.key() == key)
            .cloned();
        self.settings.mail_pin = server.as_ref().map(mail::Server::key);
        let pin = async move { mail::pin(server.as_ref()).await };
        self.bridge
            .latest("mail.pin", pin, |s, pinned| match pinned {
                Ok(()) => s.find_mail(),
                Err(error) => s.fail("The mail server wasn't remembered", error),
            });
    }
}

pub fn view(s: &App, k: &Kit, layer: &mut Vec<El>) {
    // The selects' lists go above the dialog that they're in...
    let mut lists = Vec::new();
    let body = col()
        .w_full()
        .gap(22.0)
        .child(general(s, k, &mut lists))
        .child(mail_section(s, k, &mut lists));
    let footer = row().w_full().child(spacer()).child(
        Button::new("Done")
            .variant(ButtonVariant::Contrast)
            .on_press(|s: &mut App| s.dialog = None)
            .build(k)
            .key("done"),
    );

    rune_kit::Dialog::new("settings-dialog", "Settings")
        .open(true)
        .width(560.0)
        .height(640.0)
        .body_padded(true)
        .body_scrollable(true)
        .child(body)
        .footer(footer)
        .on_close(|s: &mut App| {
            s.open = None;
            s.dialog = None;
        })
        .build(k, layer);
    layer.append(&mut lists);
}

fn general(s: &App, k: &Kit, lists: &mut Vec<El>) -> El {
    let selected = THEMES
        .iter()
        .position(|(_, theme)| *theme == s.settings.theme);
    let theme = SegmentedControl::new(&THEMES.map(|(label, _)| label), selected)
        .key("theme")
        .label("Theme")
        .fit()
        .on_pick(|s: &mut App, picked, tx| {
            if let Some((_, theme)) = THEMES.get(picked) {
                s.settings.theme = *theme;
                tx.set_color_scheme(theme::scheme(*theme));
                s.store_settings();
            }
        })
        .build(k);
    let editor = Select::new("editor", &Editor::ALL.map(Editor::label))
        .label("Editor")
        .appearance(SelectAppearance::Field)
        .width(200.0)
        .current(Some(s.settings.editor.label()))
        .open(s.open == Some("editor"))
        .on_toggle(|s: &mut App| s.toggle_open("editor"))
        .on_close(|s: &mut App| s.open = None)
        .on_choose(|s: &mut App, label, _: &mut Tx| {
            s.open = None;
            if let Some(editor) = Editor::ALL
                .into_iter()
                .find(|editor| editor.label() == label)
            {
                s.settings.editor = editor;
                s.store_settings();
            }
        })
        .build(k, lists);
    let php = TextInput::new(&s.form.php_path)
        .width(None)
        .placeholder("Found automatically")
        .on_edit(|s: &mut App| &mut s.form.php_path)
        .on_change(|s: &mut App, _| s.paths_changed())
        .build(k)
        .key("php-path");

    section(k, "General")
        .child(setting(k, "Theme", "", theme))
        .child(setting(k, "Editor", "Opens files from stack traces.", editor))
        .child(
            Field::new()
                .label("PHP binary")
                .suffix("For PHP projects. Leave it empty to use the project's own, then Herd's or the one on your PATH.")
                .control(php)
                .build(k),
        )
        .child(setting(
            k,
            "Notifications for errors",
            "When the active project logs one and Nexus isn't in front.",
            Switch::new(s.settings.notify_errors)
                .key("notify-errors")
                .label("Notifications for errors")
                .hide_label()
                .on_toggle(|s: &mut App| {
                    s.settings.notify_errors = !s.settings.notify_errors;
                    s.store_settings();
                })
                .build(k),
        ))
}

fn mail_section(s: &App, k: &Kit, lists: &mut Vec<El>) -> El {
    const AUTOMATIC: &str = "";

    let mut options = vec![SelectOption::new(AUTOMATIC, "Automatic")];
    options.extend(s.mail.servers().iter().map(|server| {
        SelectOption::new(server.key(), server.kind.label()).detail(server.url.clone())
    }));
    let pin = s.settings.mail_pin.as_deref().unwrap_or(AUTOMATIC);
    if !options.iter().any(|option| option.id() == pin) {
        options.push(
            SelectOption::new(pin, "Not running")
                .detail(pin.split_once('|').map_or(pin, |(_, url)| url).to_owned()),
        );
    }
    let server = Select::options("mail-server", options)
        .label("Mail server")
        .appearance(SelectAppearance::Field)
        .width(260.0)
        .current(Some(pin))
        .open(s.open == Some("mail-server"))
        .on_toggle(|s: &mut App| s.toggle_open("mail-server"))
        .on_close(|s: &mut App| s.open = None)
        .on_choose(|s: &mut App, key, _: &mut Tx| {
            s.open = None;
            s.pin_mail_server(key);
        })
        .build(k, lists);
    let url = TextInput::new(&s.form.mail_url)
        .width(None)
        .placeholder("http://127.0.0.1:8025")
        .on_edit(|s: &mut App| &mut s.form.mail_url)
        .on_change(|s: &mut App, _| s.paths_changed())
        .build(k)
        .key("mail-url");

    section(k, "Mail")
        .child(setting(
            k,
            "Server",
            "Which one to read when several are running.",
            server,
        ))
        .child(
            Field::new()
                .label("Another address")
                .suffix("Nexus finds smtp4dev, Mailpit and MailHog on their usual ports by itself.")
                .control(url)
                .build(k),
        )
        .child(setting(
            k,
            "Notifications for mail",
            "When a message arrives and Nexus isn't in front.",
            Switch::new(s.settings.notify_mail)
                .key("notify-mail")
                .label("Notifications for mail")
                .hide_label()
                .on_toggle(|s: &mut App| {
                    s.settings.notify_mail = !s.settings.notify_mail;
                    s.store_settings();
                })
                .build(k),
        ))
        .child(mailpit_setting(s, k))
}

fn mailpit_setting(s: &App, k: &Kit) -> El {
    let control = match s.form.mailpit {
        Mailpit::Absent => Button::new("Download")
            .leading_with(|color| icon(&icons::DOWN, 14.0).color(color))
            .on_press(App::download_mailpit)
            .build(k)
            .key("download-mailpit"),
        Mailpit::Downloading(part) => col().w(160.0).child(
            Progress::new(Some(part))
                .label("Downloading Mailpit")
                .build(k),
        ),
        Mailpit::Busy => rune_kit::Spinner::new().build(k),
        Mailpit::Installed => Button::new("Remove")
            .variant(ButtonVariant::GhostMuted)
            .leading_with(|color| icon(&icons::TRASH, 14.0).color(color))
            .on_press(App::remove_mailpit)
            .build(k)
            .key("remove-mailpit"),
    };
    let mut block = col().w_full().gap(10.0).child(setting(
        k,
        "Nexus's own Mailpit",
        &format!(
            "For when no other mail server is running. Version {}.",
            mailpit::VERSION
        ),
        control,
    ));

    if s.form.mailpit == Mailpit::Installed {
        let selected = MODES
            .iter()
            .position(|(_, mode)| *mode == s.settings.mailpit_mode);
        block = block.child(
            SegmentedControl::new(&MODES.map(|(label, _)| label), selected)
                .key("mailpit-mode")
                .label("When Mailpit runs")
                .on_pick(|s: &mut App, picked, _| {
                    if let Some((_, mode)) = MODES.get(picked) {
                        s.set_mailpit_mode(*mode);
                    }
                })
                .build(k),
        );
    }

    block
}

fn section(k: &Kit, title: &str) -> El {
    col().w_full().gap(14.0).child(
        text(title.to_owned())
            .font(k.ty.ui_medium)
            .color(k.c.text_muted)
            .role("heading")
            .level(3),
    )
}

/// A label with its control at the other end of the row.
fn setting(k: &Kit, label: &str, hint: &str, control: El) -> El {
    let mut about = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(2.0)
        .child(text(label.to_owned()).font(k.ty.ui).color(k.c.text_base));
    if !hint.is_empty() {
        about = about.child(theme::muted(k, hint).wrap());
    }

    row()
        .w_full()
        .gap(16.0)
        .center_y()
        .child(about)
        .child(control)
}
