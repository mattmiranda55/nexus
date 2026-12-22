//! Messages from Nexus: toasts in the window, and notifications while it isn't in front.

use std::time::Duration;

use rune::{El, Tx};
use rune_kit::{Kit, Toast, ToastRegion, glyphs};
use rune_laravel::Emitter;
use rune_notify::{Click, Identity, Notification};

use super::{App, Place, Tab, icons};

const SHOWN_FOR: Duration = Duration::from_secs(6);

pub struct Notice {
    id: u64,
    failed: bool,
    title: String,
    text: String,
}

impl App {
    /// Tells the user that something they asked for didn't work.
    pub fn fail(&mut self, title: &str, error: impl std::fmt::Display) {
        self.notice(true, title, error.to_string());
    }

    pub fn tell(&mut self, title: &str, text: impl Into<String>) {
        self.notice(false, title, text.into());
    }

    fn notice(&mut self, failed: bool, title: &str, text: String) {
        self.next_notice += 1;
        let id = self.next_notice;
        // The same failure on every retry shouldn't pile up...
        self.notices
            .retain(|notice| notice.title != title || notice.text != text);
        self.notices.push(Notice {
            id,
            failed,
            title: title.to_owned(),
            text,
        });
        let wait = async { tokio::time::sleep(SHOWN_FOR).await };
        self.bridge.call(wait, move |s, ()| s.dismiss(id));
    }

    fn dismiss(&mut self, id: u64) {
        self.notices.retain(|notice| notice.id != id);
    }
}

pub fn view(s: &App, k: &Kit) -> Option<El> {
    if s.notices.is_empty() {
        return None;
    }

    let region = s.notices.iter().fold(ToastRegion::new(), |region, notice| {
        let id = notice.id;
        let glyph = if notice.failed {
            &glyphs::WARNING
        } else {
            &glyphs::CIRCLE_CHECK
        };
        region.toast(
            Toast::new(format!("notice-{id}"), notice.title.clone())
                .description(notice.text.clone())
                .icon(k, glyph)
                .on_close(move |s: &mut App| s.dismiss(id))
                .build(k),
        )
    });

    Some(region.build(k))
}

/// Tells the system who notifications come from. Windows needs it before a window opens.
pub fn register() {
    if let Err(error) = rune_notify::register(&Identity::new(super::APP_ID, "Nexus")) {
        tracing::warn!(error, "Notifications aren't available");
    }
}

/// A click brings the window forward and opens what the notification was about.
pub fn listen(emitter: Emitter<App>) {
    rune_notify::on_click(move |click: Click| {
        let message = click.get("message").map(str::to_owned);
        let project = click.get("project").and_then(|id| id.parse().ok());
        emitter.emit(move |s| {
            rune_notify::bring_to_front();
            if let Some(message) = message {
                s.place = Place::Mail;
                s.open_message(message);
            } else if let Some(project) = project {
                s.select_project(project);
                s.tab = Tab::Logs;
            }
        });
    });
}

impl App {
    /// Posts a notification, unless the window is in front and shows the same thing itself.
    pub fn post(&self, notification: Notification) {
        if self.focused {
            return;
        }
        // On Linux the first one waits for the session bus...
        self.bridge.call(
            async {
                let _ =
                    laravel::task::spawn_blocking(move || rune_notify::post(&notification)).await;
            },
            |_, ()| {},
        );
    }
}

/// A question before something that can't be undone.
pub fn confirm(
    k: &Kit,
    layer: &mut Vec<El>,
    title: &str,
    text: String,
    action: &str,
    confirmed: impl Fn(&mut App, &mut Tx) + 'static,
) {
    use rune_kit::{Button, ButtonVariant, Dialog};

    let buttons = rune::row()
        .w_full()
        .gap(8.0)
        .justify_end()
        .child(
            Button::new("Cancel")
                .on_press(|s: &mut App| s.dialog = None)
                .build(k)
                .key("cancel")
                .autofocus(),
        )
        .child(
            Button::new(action)
                .variant(ButtonVariant::Danger)
                .leading_with(|color| rune::icon(&icons::TRASH, 14.0).color(color))
                .on_press(move |s: &mut App, tx: &mut Tx| {
                    s.dialog = None;
                    confirmed(s, tx);
                })
                .build(k)
                .key("confirm"),
        );

    Dialog::alert("confirm-dialog", title)
        .description(text)
        .footer(buttons)
        .open(true)
        .fit()
        .width(420.0)
        .on_close(|s: &mut App| s.dialog = None)
        .build(k, layer);
}
