use rune::{El, FileDialogOptions, PointerPress, Tx};
use rune_kit::shell::{Sidebar, SidebarRow, SidebarSection};
use rune_kit::{
    Badge, BadgeVariant, IconButton, IconButtonVariant, Kit, MenuItem, context_menu, glyphs,
};

use super::{App, Dialog, Place, icons, theme};
use crate::models::Project;

pub fn view(s: &App, k: &Kit, layer: &mut Vec<El>) -> El {
    let unread = s.mail.unread();
    let mut mail = SidebarRow::new("Mail")
        .icon(&icons::MAIL)
        .height(32.0)
        .selected(s.place == Place::Mail)
        .on_select(|s: &mut App, _| s.place = Place::Mail);
    if unread > 0 {
        mail = mail.trailing(
            Badge::new(unread.to_string())
                .variant(BadgeVariant::Accent)
                .a11y_label(format!("{unread} unread"))
                .build(k),
        );
    }

    let add = IconButton::new(&glyphs::PLUS)
        .variant(IconButtonVariant::GhostMuted)
        .label("Add a project")
        .on_press(|_: &mut App, tx: &mut Tx| pick_project(tx))
        .build(k)
        .key("add-project");
    let projects = SidebarSection::new("Projects")
        .action(add)
        .rows(s.projects.iter().map(|project| row(s, k, project)));

    let list = Sidebar::new()
        .label("Mail and projects")
        .header(mail.build(k).key("mail"))
        .section(projects)
        .footer(
            SidebarRow::new("Settings")
                .icon(&icons::SETTINGS)
                .height(32.0)
                .on_select(|s: &mut App, _| s.open_settings())
                .build(k)
                .key("settings"),
        )
        .build(k);

    menu(s, k, list, layer)
}

fn row(s: &App, k: &Kit, project: &Project) -> El {
    let id = project.id;
    let active = s.settings.active_project_id == Some(id);

    SidebarRow::new(project.name.clone())
        .height(45.0)
        .avatar(theme::language_badge(project.language))
        .subtitle(home_relative(&project.path))
        .selected(active && s.place == Place::Project)
        .on_select(move |s: &mut App, _| s.select_project(id))
        .build(k)
        .key(format!("project-{id}"))
        .help(project.path.clone())
        .on_secondary_press(move |s: &mut App, point: PointerPress, _: &mut Tx| {
            s.project_menu = Some((id, point));
        })
}

fn menu(s: &App, k: &Kit, list: El, layer: &mut Vec<El>) -> El {
    let (id, point) = s
        .project_menu
        .map_or((0, None), |(id, point)| (id, Some(point)));

    context_menu("project-menu", list, point)
        .item(MenuItem::new("Copy path").icon(&glyphs::COPY).on_select_tx(
            move |s: &mut App, tx: &mut Tx| {
                s.project_menu = None;
                if let Some(project) = s.project(id) {
                    tx.copy(project.path.clone());
                }
            },
        ))
        .item(
            MenuItem::new("Show in file manager")
                .icon(&glyphs::FOLDER_OPEN)
                .on_select_tx(move |s: &mut App, tx: &mut Tx| {
                    s.project_menu = None;
                    if let Some(path) = s.project(id).map(|project| project.path.clone())
                        && let Err(error) = tx.reveal_path(&path)
                    {
                        s.fail("The folder didn't open", error);
                    }
                }),
        )
        .separator()
        .item(
            MenuItem::new("Remove from Nexus…")
                .icon(&icons::TRASH)
                .danger(true)
                .on_select(move |s: &mut App| {
                    s.project_menu = None;
                    s.dialog = Some(Dialog::RemoveProject(id));
                }),
        )
        .on_close(|s: &mut App| s.project_menu = None)
        .build(k, layer)
}

pub fn pick_project(tx: &mut Tx) {
    let options = FileDialogOptions {
        title: "Choose a Laravel project".into(),
        ..FileDialogOptions::default()
    };

    tx.open_folder(options, |s: &mut App, result, _: &mut Tx| match result {
        Ok(Some(folder)) => s.add_project(folder),
        Ok(None) => {}
        Err(error) => s.fail("The folder picker didn't open", error),
    });
}

fn home_relative(path: &str) -> String {
    let Some(home) = crate::paths::home() else {
        return path.to_owned();
    };
    let home = home.to_string_lossy();

    match path.strip_prefix(&*home) {
        Some(rest) if rest.starts_with(['/', '\\']) => format!("~{rest}"),
        _ => path.to_owned(),
    }
}
