//! The dialogs about servers.

use std::cell::RefCell;
use std::net::IpAddr;
use std::path::Path;
use std::time::Duration;

use egui::{Id, Key, ScrollArea, Ui};
use fm_config::Connection;
use fm_core::{Cause, Certificate, Challenge, Trust, tune};
use fm_engine::Servers;
use fm_ui::t;
use fm_ui::text::file_size;
use fm_ui::theme::{ControlKind, TextRole, TextStyle};
use fm_ui::widgets::{
    Button, Dialog as Window, DialogButton, Notice, Select, Text, TextField, check, side_by_side,
};

use super::form::{Answer, Form, Kind, Login, Removal, Shelf, finished};
use super::kinds::{self, Field, Hint, Input, Row};
use super::{answer, disconnect, find, list_servers, question, wake};
use crate::args::remote_url;
use crate::commands::Command;
use crate::commands::transfer::DROPPED;
use crate::screen::{ScreenCx, ScreenOut};
use crate::startup::spawn;

/// While an empty window waits for files.
const LOOK_AGAIN: Duration = Duration::from_millis(100);
/// The height of a list of folders.
const SHELF: f32 = 240.0;
/// The argument of `app.open` for what the dialog of the system has answered.
pub(crate) const PICKED: &str = "picked";

pub(super) enum Dialog {
    Form(Box<Form>),
    Login(Box<Login>),
    /// Whether to forget this server.
    Remove(Box<Removal>),
}

/// What a pass has made of the dialog.
enum Next {
    Stay,
    Close,
    Open(Dialog),
}

/// Runs in every pass of egui, in the browser and in the viewer. `folder` is the one that the
/// browser shows.
pub(crate) fn show(ui: &Ui, cx: &ScreenCx<'_>, folder: Option<&Path>, out: &mut ScreenOut) {
    let places = &cx.window.places;
    places.register(ui.ctx());
    if places.waits.get() {
        ui.ctx().request_repaint_after(LOOK_AGAIN);
    }
    if folder.is_some_and(|folder| remote_url(folder).is_some()) {
        if !places.dropped.borrow().is_empty() {
            out.commands.push(Command {
                arg: Some(DROPPED.into()),
                ..Command::new("files.paste")
            });
        }
    } else {
        let dropped = places.dropped.take();
        if !dropped.is_empty() {
            places.picks.look(dropped);
        }
    }
    if places.picks.has_some() {
        out.commands.push(Command {
            arg: Some(PICKED.into()),
            ..Command::new("app.open")
        });
    }
    let pressed = places.pressed.take();
    let is_pressed = |name: &str| pressed.as_deref() == Some(name);
    // It holds up a connection, so it comes before anything else.
    if let Some((number, challenge)) = question() {
        if let Some(trust) = ask_trust(ui, &challenge, &is_pressed) {
            answer(number, trust);
            ui.ctx().request_repaint();
        }
        return;
    }
    let mut dialog = places.dialog.borrow_mut();
    let next = match &mut *dialog {
        None => return,
        Some(Dialog::Form(form)) => show_form(ui, cx, form, &is_pressed, out),
        Some(Dialog::Login(login)) => show_login(ui, cx, login, &is_pressed, out),
        Some(Dialog::Remove(removal)) => show_remove(ui, cx, removal, &is_pressed),
    };
    match next {
        Next::Stay => return,
        Next::Close => *dialog = None,
        Next::Open(other) => *dialog = Some(other),
    }
    ui.ctx().request_repaint();
}

fn ask_trust(ui: &Ui, challenge: &Challenge, is_pressed: &dyn Fn(&str) -> bool) -> Option<Trust> {
    let changed = challenge.previous.is_some();
    let host = format!("{}:{}", challenge.host, challenge.port);
    let about = challenge.certificate.as_ref();
    let title = match (changed, about) {
        (true, None) => t!("places-trust-changed-title", host = host.as_str()),
        (true, Some(_)) => t!("places-certificate-changed-title", host = host.as_str()),
        (false, _) => t!("places-trust-title", host = host.as_str()),
    };
    let (cancel, once) = (t!("places-cancel"), t!("places-trust-once"));
    let remember = t!("places-trust-remember");
    let last = if changed {
        ControlKind::Danger
    } else {
        ControlKind::Primary
    };
    let buttons = [
        DialogButton::new(&cancel, ControlKind::Plain),
        DialogButton::new(&once, ControlKind::Plain),
        DialogButton::new(&remember, last),
    ];
    let window = Window::new(Id::unique("host key"), &title, &buttons, 0);
    let pressed = window.show(ui.ctx(), |ui| {
        let (text, role) = match (changed, about) {
            (true, _) => (t!("places-trust-changed"), TextRole::Danger),
            (false, None) => (t!("places-trust-text"), TextRole::Secondary),
            (false, Some(_)) => (t!("places-certificate-text"), TextRole::Secondary),
        };
        ui.add(Text::new(text).role(role).wrap());
        let key = Text::new(&*challenge.fingerprint).style(TextStyle::BodyStrong);
        ui.add(key.wrap());
        if let Some(about) = about {
            for (text, role) in describe(about) {
                ui.add(Text::new(text).role(role).wrap());
            }
        } else {
            let kind = t!("places-trust-kind", kind = challenge.algorithm.as_str());
            ui.add(Text::new(kind).role(TextRole::Muted));
        }
        if let Some(previous) = &challenge.previous {
            let text = t!("places-trust-previous", key = previous.as_str());
            ui.add(Text::new(text).role(TextRole::Danger).wrap());
        }
    });
    match pressed {
        Some(0) => Some(Trust::Refuse),
        Some(1) => Some(Trust::Once),
        Some(_) => Some(Trust::Remember),
        None if is_pressed("cancel") => Some(Trust::Refuse),
        None if is_pressed("once") => Some(Trust::Once),
        None if is_pressed("remember") => Some(Trust::Remember),
        None => None,
    }
}

/// What a certificate says about itself, line by line.
fn describe(about: &Certificate) -> Vec<(String, TextRole)> {
    let mut lines = Vec::new();
    if !about.subject.is_empty() {
        let text = t!("places-certificate-subject", name = about.subject.as_str());
        lines.push((text, TextRole::Muted));
    }
    if !about.issuer.is_empty() && about.issuer != about.subject {
        let text = t!("places-certificate-issuer", name = about.issuer.as_str());
        lines.push((text, TextRole::Muted));
    }
    if !about.hosts.is_empty() {
        let hosts = about.hosts.join(", ");
        lines.push((
            t!("places-certificate-hosts", names = hosts),
            TextRole::Muted,
        ));
    }
    if !about.until.is_empty() {
        let (from, until) = (about.from.as_str(), about.until.as_str());
        if about.is_outdated {
            let text = t!("places-certificate-outdated", from = from, until = until);
            lines.push((text, TextRole::Danger));
        } else {
            let text = t!("places-certificate-valid", from = from, until = until);
            lines.push((text, TextRole::Muted));
        }
    }
    lines
}

/// A field that gets the focus at the start. Returns whether Enter has left it.
fn field(ui: &mut Ui, field: TextField<'_>, focus: bool) -> bool {
    let response = field.show(ui);
    if focus {
        response.request_focus();
    }
    response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))
}

fn id(name: &str) -> Id {
    Id::unique("server").with(name)
}

fn show_form(
    ui: &Ui,
    cx: &ScreenCx<'_>,
    form: &mut Form,
    is_pressed: &dyn Fn(&str) -> bool,
    out: &mut ScreenOut,
) -> Next {
    match finished(&mut form.work) {
        Some(Answer::Tested(Ok(()))) => form.result = Some(Ok(t!("places-works"))),
        Some(Answer::Tested(Err(failure))) => match failure.cause {
            // Nothing secret has gone out over HTTPS yet, so this goes on by itself.
            Some(Cause::NeedsHttps { port }) if !form.https => {
                form.use_https(port);
                form.test(cx.engine.servers());
            }
            _ => form.result = Some(Err(failure.text)),
        },
        Some(Answer::Folders(Ok(shelf))) => form.shelf = Some(shelf),
        Some(Answer::Folders(Err(failure))) => match failure.cause {
            Some(Cause::NeedsHttps { port }) if !form.https => {
                form.use_https(port);
                form.browse(cx.engine.servers(), String::new());
            }
            _ => form.result = Some(Err(failure.text)),
        },
        Some(Answer::Saved(Ok((folder, refused)))) => {
            if let Some(reason) = refused {
                tell_key_store(out, &reason);
            }
            if form.old.is_none() {
                out.commands.push(open(&folder));
            }
            return Next::Close;
        }
        Some(Answer::Saved(Err(error))) => {
            form.result = Some(Err(t!("places-not-saved", reason = error)));
        }
        None => {}
    }
    let title = match &form.old {
        Some(old) => t!("places-edit-title", name = old.to_string()),
        None => t!("places-add-title"),
    };
    let is_idle = form.work.is_none();
    let (remove, test) = (t!("places-remove"), t!("places-test"));
    let (cancel, save) = (t!("places-cancel"), t!("places-save"));
    let mut buttons = vec![
        DialogButton::new(&test, ControlKind::Plain).enabled(is_idle),
        DialogButton::new(&cancel, ControlKind::Plain),
        DialogButton::new(&save, ControlKind::Primary).enabled(is_idle),
    ];
    if form.old.is_some() {
        buttons.push(DialogButton::new(&remove, ControlKind::Danger).enabled(is_idle));
    }
    let mut wish = Wish::default();
    let mut pick = None;
    let window = Window::new(Id::unique("server form"), &title, &buttons, 1).form();
    let pressed = window.show(ui.ctx(), |ui| {
        ui.add_enabled_ui(is_idle, |ui| match &form.shelf {
            Some(shelf) => pick = show_shelf(ui, shelf),
            None => wish = fields(ui, form),
        });
        let (text, role) = match (&form.work, &form.result) {
            (Some(work), _) if work.kind != Kind::Save => {
                (t!("places-testing"), TextRole::Secondary)
            }
            (Some(_), _) => (t!("places-saving"), TextRole::Secondary),
            (None, Some(Ok(text))) => (text.clone(), TextRole::Ok),
            (None, Some(Err(text))) => (text.clone(), TextRole::Danger),
            (None, None) => return,
        };
        ui.add(Text::new(text).role(role).wrap());
    });
    let on = |index: usize, name: &str| pressed == Some(index) || is_pressed(name);
    if on(1, "cancel") {
        if let Some(work) = &form.work {
            work.cancel.cancel();
        }
        return Next::Close;
    }
    if !is_idle {
        return Next::Stay;
    }
    let folder = form.folder.trim().trim_matches('/').to_owned();
    let look = match pick {
        Some(Pick::Look(path)) => Some(path),
        Some(Pick::Take) => {
            if let Some(shelf) = form.shelf.take() {
                form.folder = shelf.path;
            }
            None
        }
        Some(Pick::Back) => {
            form.shelf = None;
            None
        }
        None => (wish.browse || is_pressed("browse")).then_some(folder),
    };
    if let Some(path) = look {
        form.browse(cx.engine.servers(), path);
        ui.ctx().request_repaint();
    } else if on(0, "test") {
        form.test(cx.engine.servers());
        ui.ctx().request_repaint();
    } else if on(2, "save") || wish.entered {
        form.save(cx.engine.servers());
        ui.ctx().request_repaint();
    } else if on(3, "remove")
        && let Some(old) = &form.old
    {
        let removal = Removal::new(old.clone(), cx.engine.servers());
        return Next::Open(Dialog::Remove(Box::new(removal)));
    }
    Next::Stay
}

/// What the fields want besides new values.
#[derive(Default)]
struct Wish {
    entered: bool,
    /// The folders of the server.
    browse: bool,
}

fn fields(ui: &mut Ui, form: &mut Form) -> Wish {
    let is_new = std::mem::take(&mut form.is_new);
    let mut wish = Wish::default();
    let mut chosen_now = None;
    side_by_side(
        ui,
        0.5,
        |ui| {
            let names: Vec<String> = kinds::ALL.iter().map(|kind| (kind.name)()).collect();
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let is_it = |kind: &kinds::Kind| std::ptr::eq(kind, form.kind);
            let chosen = kinds::ALL.iter().position(is_it).unwrap_or(0);
            let name = t!("places-type");
            if let Some(other) = Select::new(&name, &names, chosen).show(ui) {
                chosen_now = Some(&kinds::ALL[other]);
            }
        },
        |ui| {
            let (name, hint) = (t!("places-name"), form.host.clone());
            let text = TextField::new(id("name"), &name, &mut form.name).hint(&hint);
            wish.entered |= field(ui, text, false);
        },
    );
    if let Some(kind) = chosen_now {
        form.choose(kind);
    }
    rows(ui, form, is_new, &mut wish);
    wish
}

/// Everything that depends on the protocol.
fn rows(ui: &mut Ui, form: &mut Form, is_new: bool, wish: &mut Wish) {
    for row in form.kind.rows {
        match row {
            Row::One(one) => input(ui, form, one, is_new, wish),
            Row::Two(share, left, right) => {
                // Both sides change the form, one after the other.
                let both = RefCell::new((&mut *form, &mut *wish));
                let part = |ui: &mut Ui, one: &Input| {
                    let (form, wish) = &mut *both.borrow_mut();
                    input(ui, form, one, is_new, wish);
                };
                side_by_side(ui, *share, |ui| part(ui, left), |ui| part(ui, right));
            }
            Row::Secure => {
                let name = if form.kind.is_web() {
                    t!("places-https")
                } else {
                    t!("places-tls")
                };
                check(ui, &mut form.https, &name);
                if !form.https {
                    let warns = tune::WARN_PLAIN.is_on() && is_public(&form.host);
                    let (text, role) = if warns {
                        (t!("places-public-no-https"), TextRole::Danger)
                    } else {
                        (t!("places-no-https"), TextRole::Muted)
                    };
                    let text = Text::new(text).style(TextStyle::Small);
                    ui.add(text.role(role).wrap());
                }
            }
            Row::Switch(option, name) => {
                let value = form.value(Field::Option(option));
                let mut is_on = !value.is_empty();
                check(ui, &mut is_on, &name());
                (if is_on { "yes" } else { "" }).clone_into(value);
            }
            Row::ReadOnly => {
                check(ui, &mut form.read_only, &t!("places-read-only"));
                check(ui, &mut form.keeps_nothing, &t!("places-keep-nothing"));
            }
        }
    }
}

fn input(ui: &mut Ui, form: &mut Form, one: &Input, is_new: bool, wish: &mut Wish) {
    let wrong = form.error.clone();
    let wrong = wrong.as_ref().filter(|(field, _)| *field == one.field);
    let hint = match one.hint {
        _ if one.field == Field::Password && form.old.is_some() => t!("places-unchanged"),
        Hint::None => String::new(),
        Hint::Example(text) => text.to_owned(),
        Hint::Text(text) => text(),
        Hint::Port => form.protocol().usual_port().to_string(),
    };
    let name = (one.name)();
    let mut text = TextField::new(id_of(one.field), &name, form.value(one.field))
        .hint(&hint)
        .error(wrong.map(|(_, text)| text.as_str()));
    if one.field == Field::Password {
        text = text.password();
    }
    let response = text.show(ui);
    if is_new && one.field == Field::Host {
        response.request_focus();
    }
    let has_left = response.lost_focus();
    wish.entered |= has_left && ui.input(|input| input.key_pressed(Key::Enter));
    match one.field {
        Field::Host => {
            let is_paste = |event: &egui::Event| matches!(event, egui::Event::Paste(_));
            let is_pasted =
                response.changed() && ui.input(|input| input.events.iter().any(is_paste));
            if has_left || is_pasted {
                form.error = form.take_address().err();
                ui.ctx().request_repaint();
            }
        }
        Field::Folder if ui.add(Button::new(&t!("places-folder-choose"))).clicked() => {
            wish.browse = true;
        }
        Field::Password => {
            let text = Text::new(t!("places-kept-in", store = key_store()));
            ui.add(text.style(TextStyle::Small).role(TextRole::Muted).wrap());
        }
        Field::KeyFile => {
            if ui.add(Button::new(&t!("places-key-choose"))).clicked() {
                form.picked.ask_for_key();
            }
            if let Some(file) = form.picked.take() {
                form.key_file = file.to_string_lossy().into_owned();
                ui.ctx().request_repaint();
            }
        }
        _ => {}
    }
}

fn id_of(field: Field) -> Id {
    id(match field {
        Field::Host => "host",
        Field::Port => "port",
        Field::Folder => "folder",
        Field::User => "user",
        Field::Password => "password",
        Field::KeyFile => "key",
        Field::Option(name) => name,
    })
}

/// Where the system keeps passwords.
fn key_store() -> String {
    if cfg!(windows) {
        t!("places-store-windows")
    } else if cfg!(target_os = "macos") {
        t!("places-store-macos")
    } else {
        t!("places-store-linux")
    }
}

/// Whether the way to a server goes over the internet, as far as its name tells.
fn is_public(host: &str) -> bool {
    const HOME: [&str; 7] = [
        ".local",
        ".lan",
        ".home",
        ".internal",
        ".home.arpa",
        ".test",
        ".ts.net",
    ];
    let host = host.trim().trim_start_matches('[').trim_end_matches(']');
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => {
            let is_shared = ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64;
            !(ip.is_private() || ip.is_loopback() || ip.is_link_local() || is_shared)
        }
        Ok(IpAddr::V6(ip)) => {
            !(ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local())
        }
        // `http://` and a path can still be in the field.
        Err(_) => {
            let is_name = |c: char| c.is_alphanumeric() || "-._".contains(c);
            host.contains('.') && host.chars().all(is_name) && {
                let host = host.to_ascii_lowercase();
                !HOME.iter().any(|end| host.ends_with(end))
            }
        }
    }
}

/// What the user does with a list of folders.
enum Pick {
    Look(String),
    Take,
    Back,
}

/// The folders of the server, in the place of the fields.
fn show_shelf(ui: &mut Ui, shelf: &Shelf) -> Option<Pick> {
    let mut pick = None;
    let text = Text::new(format!("/{}", shelf.path)).style(TextStyle::BodyStrong);
    ui.add(text.wrap());
    if !shelf.path.is_empty() && ui.add(Button::new(&t!("places-folder-up"))).clicked() {
        let up = shelf.path.rsplit_once('/').map_or("", |(up, _)| up);
        pick = Some(Pick::Look(up.to_owned()));
    }
    let list = ScrollArea::vertical().max_height(SHELF);
    list.auto_shrink([false, true]).show(ui, |ui| {
        for name in &shelf.folders {
            if ui.add(Button::new(name)).clicked() {
                let path = format!("{}/{name}", shelf.path);
                pick = Some(Pick::Look(path.trim_start_matches('/').to_owned()));
            }
        }
        if shelf.folders.is_empty() {
            let text = Text::new(t!("places-folder-none"));
            ui.add(text.role(TextRole::Muted).wrap());
        }
    });
    if ui.add(Button::new(&t!("places-folder-take"))).clicked() {
        pick = Some(Pick::Take);
    }
    if ui.add(Button::new(&t!("places-folder-back"))).clicked() {
        pick = Some(Pick::Back);
    }
    pick
}

fn show_login(
    ui: &Ui,
    cx: &ScreenCx<'_>,
    login: &mut Login,
    is_pressed: &dyn Fn(&str) -> bool,
    out: &mut ScreenOut,
) -> Next {
    match finished(&mut login.work) {
        Some(Answer::Saved(Ok((folder, refused)))) => {
            if let Some(reason) = refused {
                tell_key_store(out, &reason);
            }
            let is_same = login.user.trim() == login.connection.user;
            out.commands.push(if is_same {
                Command::new("places.retry")
            } else {
                open(&folder)
            });
            return Next::Close;
        }
        Some(Answer::Saved(Err(error))) => login.error = Some(error),
        Some(Answer::Tested(_) | Answer::Folders(_)) | None => {}
    }
    let title = t!("places-login-title", name = login.connection.to_string());
    let (cancel, sign_in) = (t!("places-cancel"), t!("places-sign-in"));
    let is_idle = login.work.is_none();
    let buttons = [
        DialogButton::new(&cancel, ControlKind::Plain),
        DialogButton::new(&sign_in, ControlKind::Primary).enabled(is_idle),
    ];
    let mut entered = false;
    let window = Window::new(Id::unique("server login"), &title, &buttons, 0).form();
    let pressed = window.show(ui.ctx(), |ui| {
        ui.add_enabled_ui(is_idle, |ui| {
            ui.add(
                Text::new(t!("places-login-text"))
                    .role(TextRole::Secondary)
                    .wrap(),
            );
            let is_new = std::mem::take(&mut login.is_new);
            let asks_for_user = login.asks_for_user();
            if asks_for_user {
                let name = t!("places-user");
                let user = TextField::new(id("login user"), &name, &mut login.user);
                let is_first = is_new && login.connection.user.is_empty();
                entered |= field(ui, user, is_first);
            }
            let name = t!("places-password");
            let password = TextField::new(id("login password"), &name, &mut login.password)
                .password()
                .error(login.error.as_deref());
            let is_first = is_new && !(asks_for_user && login.connection.user.is_empty());
            entered |= field(ui, password, is_first);
            check(ui, &mut login.remember, &t!("places-remember"));
        });
    });
    if pressed == Some(0) || is_pressed("cancel") {
        return Next::Close;
    }
    if is_idle && (pressed == Some(1) || is_pressed("login") || entered) {
        login.save(cx.engine.servers());
        ui.ctx().request_repaint();
    }
    Next::Stay
}

fn show_remove(
    ui: &Ui,
    cx: &ScreenCx<'_>,
    removal: &mut Removal,
    is_pressed: &dyn Fn(&str) -> bool,
) -> Next {
    let connection = &removal.connection;
    let title = t!("places-remove-title", name = connection.to_string());
    let (cancel, remove) = (t!("places-cancel"), t!("places-remove"));
    let buttons = [
        DialogButton::new(&cancel, ControlKind::Plain),
        DialogButton::new(&remove, ControlKind::Danger),
    ];
    let window = Window::new(Id::unique("server remove"), &title, &buttons, 0);
    let pressed = window.show(ui.ctx(), |ui| {
        let text = Text::new(t!("places-remove-text")).role(TextRole::Secondary);
        ui.add(text.wrap());
        let kept = removal.kept();
        if kept > 0 {
            let text = t!("places-remove-files", size = file_size(kept));
            check(ui, &mut removal.with_files, &text);
        }
    });
    if pressed == Some(0) || is_pressed("cancel") {
        return Next::Close;
    }
    let (connection, with_files) = (&removal.connection, removal.with_files);
    if pressed != Some(1) && !is_pressed("remove") {
        return Next::Stay;
    }
    disconnect(cx.engine, connection);
    let (servers, id) = (cx.engine.servers(), connection.id());
    let removed = spawn("servers", move || {
        if let Some(known) = find(&id) {
            if let Err(error) = servers.remove(&known) {
                tracing::warn!(error, "cannot remove a connection");
            }
            if with_files && let Err(error) = forget(&servers, &known) {
                tracing::warn!(error, "cannot remove the files of a server");
            }
        }
        list_servers(&servers);
        wake();
    });
    if let Err(error) = removed {
        tracing::error!(%error, "cannot remove a connection");
    }
    Next::Close
}

/// All that this computer has of a server.
fn forget(servers: &Servers, connection: &Connection) -> Result<(), String> {
    servers.forget_files(connection)?;
    servers.forget_offline(connection)
}

/// The connection works all the same, but only until the program ends.
fn tell_key_store(out: &mut ScreenOut, reason: &str) {
    tracing::warn!(reason, "the key store does not take a password");
    out.notices.push(Notice::new(t!("places-key-store")));
}

fn open(folder: &std::path::Path) -> Command {
    Command {
        arg: Some(folder.to_string_lossy().into()),
        ..Command::new("places.open")
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;
    use fm_config::Protocol;
    use fm_ui::Theme;
    use fm_ui::theme::install_bundled_fonts;

    use super::*;

    /// A protocol that nobody has, with two fields. The dialog knows nothing about it.
    static STRANGE: kinds::Kind = kinds::Kind {
        name: || "Strange".to_owned(),
        protocol: Protocol::Sftp,
        secure: None,
        provider: "",
        needs_user: false,
        rows: &[
            Row::One(Input {
                field: Field::Host,
                name: || "Tower".to_owned(),
                hint: Hint::None,
            }),
            Row::One(Input {
                field: Field::Option("drawer"),
                name: || "Drawer".to_owned(),
                hint: Hint::Example("top"),
            }),
        ],
    };

    #[test]
    fn a_protocol_brings_its_own_fields() {
        let mut form = Form::new(None);
        form.kind = &STRANGE;
        "bottom".clone_into(form.value(Field::Option("drawer")));
        let draw = |ui: &mut Ui, (form, has_fonts): &mut (Form, bool)| {
            if *has_fonts {
                rows(ui, form, false, &mut Wish::default());
            }
        };
        let mut harness = Harness::builder()
            .with_size([400.0, 400.0])
            .build_ui_state(draw, (form, false));
        install_bundled_fonts(&harness.ctx);
        Theme::default().apply(&harness.ctx);
        harness.state_mut().1 = true;
        harness.run_steps(3);
        assert!(harness.query_all_by_label("Tower").count() > 0);
        assert!(harness.query_all_by_label("Drawer").count() > 0);
        assert_eq!(harness.query_all_by_label("Port").count(), 0);
        let (form, _) = harness.state_mut();
        assert_eq!(form.value(Field::Option("drawer")), "bottom");
    }

    #[test]
    fn the_internet_is_told_from_the_home_network() {
        for host in ["nas", "nas.local", "192.168.1.4", "::1", "100.64.0.9", ""] {
            assert!(!is_public(host), "{host}");
        }
        for host in ["files.example.org", "8.8.8.8", "2001:db8::1"] {
            assert!(is_public(host), "{host}");
        }
    }
}
