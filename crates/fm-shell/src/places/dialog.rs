//! The dialogs about servers.

use std::time::Duration;

use egui::{Id, Key, Ui};
use fm_core::{Cause, Certificate, Challenge, Trust};
use fm_ui::t;
use fm_ui::text::file_size;
use fm_ui::theme::{ControlKind, TextRole, TextStyle};
use fm_ui::widgets::{
    Button, Dialog as Window, DialogButton, Notice, Select, Text, TextField, check, side_by_side,
};

use super::form::{Answer, Field, Form, Kind, Login, Removal, finished};
use super::{answer, disconnect, find, list_servers, question, wake};
use crate::args::remote_url;
use crate::commands::Command;
use crate::commands::transfer::DROPPED;
use crate::screen::{ScreenCx, ScreenOut};
use crate::startup::spawn;
use crate::state::Mode;

/// While an empty window waits for files.
const LOOK_AGAIN: Duration = Duration::from_millis(100);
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

/// Runs in every pass of egui, in the browser and in the viewer.
pub(crate) fn show(ui: &Ui, cx: &ScreenCx<'_>, out: &mut ScreenOut) {
    let places = &cx.window.places;
    places.register(ui.ctx());
    if places.waits.get() {
        ui.ctx().request_repaint_after(LOOK_AGAIN);
    }
    let in_browser = cx.window.mode == Mode::Browser;
    let folder = cx.window.browser.folder().filter(|_| in_browser);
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
    let mut entered = false;
    let window = Window::new(Id::unique("server form"), &title, &buttons, 1).form();
    let pressed = window.show(ui.ctx(), |ui| {
        ui.add_enabled_ui(is_idle, |ui| entered = fields(ui, form));
        let (text, role) = match (&form.work, &form.result) {
            (Some(work), _) if work.kind == Kind::Test => {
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
    if on(0, "test") {
        form.test(cx.engine.servers());
        ui.ctx().request_repaint();
    } else if on(2, "save") || entered {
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

/// Returns whether Enter was pressed in one of them.
fn fields(ui: &mut Ui, form: &mut Form) -> bool {
    let wrong = form.error.clone();
    let error = |at: Field| {
        let wrong = wrong.as_ref().filter(|(field, _)| *field == at);
        wrong.map(|(_, text)| text.as_str())
    };
    let is_new = std::mem::take(&mut form.is_new);
    let mut entered = false;
    side_by_side(
        ui,
        0.5,
        |ui| {
            let choices = [t!("places-copyparty"), t!("places-sftp")];
            let choices = [choices[0].as_str(), choices[1].as_str()];
            let chosen = usize::from(form.is_sftp);
            let name = t!("places-type");
            if let Some(other) = Select::new(&name, &choices, chosen).show(ui) {
                form.is_sftp = other == 1;
            }
        },
        |ui| {
            let (name, hint) = (t!("places-name"), form.host.clone());
            let text = TextField::new(id("name"), &name, &mut form.name).hint(&hint);
            entered |= field(ui, text, false);
        },
    );
    let usual = form.protocol().usual_port().to_string();
    let mut address = (false, false);
    let (host, port) = side_by_side(
        ui,
        0.75,
        |ui| {
            let name = t!("places-host");
            let text = TextField::new(id("host"), &name, &mut form.host)
                .hint("nas.local")
                .error(error(Field::Host));
            let response = text.show(ui);
            if is_new {
                response.request_focus();
            }
            address = (response.lost_focus(), response.changed());
            response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))
        },
        |ui| {
            let name = t!("places-port");
            let text = TextField::new(id("port"), &name, &mut form.port)
                .hint(&usual)
                .error(error(Field::Port));
            field(ui, text, false)
        },
    );
    let (has_left, has_changed) = address;
    let is_paste = |event: &egui::Event| matches!(event, egui::Event::Paste(_));
    let is_pasted = has_changed && ui.input(|input| input.events.iter().any(is_paste));
    if has_left || is_pasted {
        form.error = form.take_address().err();
        ui.ctx().request_repaint();
    }
    entered |= host | port;
    if !form.is_sftp {
        check(ui, &mut form.https, &t!("places-https"));
        if !form.https {
            let text = Text::new(t!("places-no-https")).style(TextStyle::Small);
            ui.add(text.role(TextRole::Muted).wrap());
        }
    }
    check(ui, &mut form.read_only, &t!("places-read-only"));
    let name = t!("places-folder");
    let text = TextField::new(id("folder"), &name, &mut form.folder)
        .hint("/")
        .error(error(Field::Folder));
    entered |= field(ui, text, false);
    let is_sftp = form.is_sftp;
    let (user, password) = side_by_side(
        ui,
        0.5,
        |ui| {
            let name = t!("places-user");
            let hint = if is_sftp {
                String::new()
            } else {
                t!("places-optional")
            };
            let text = TextField::new(id("user"), &name, &mut form.user)
                .hint(&hint)
                .error(error(Field::User));
            field(ui, text, false)
        },
        |ui| {
            let name = if is_sftp {
                t!("places-passphrase")
            } else {
                t!("places-password")
            };
            let hint = if form.old.is_some() {
                t!("places-unchanged")
            } else {
                String::new()
            };
            let text = TextField::new(id("password"), &name, &mut form.password)
                .hint(&hint)
                .password()
                .error(error(Field::Password));
            field(ui, text, false)
        },
    );
    entered |= user | password;
    if is_sftp {
        let (name, hint) = (t!("places-key-file"), t!("places-key-usual"));
        let text = TextField::new(id("key"), &name, &mut form.key_file)
            .hint(&hint)
            .error(error(Field::KeyFile));
        entered |= field(ui, text, false);
        if ui.add(Button::new(&t!("places-key-choose"))).clicked() {
            form.picked.ask_for_key();
        }
        if let Some(file) = form.picked.take() {
            form.key_file = file.to_string_lossy().into_owned();
            ui.ctx().request_repaint();
        }
    }
    entered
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
        Some(Answer::Tested(_)) | None => {}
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
            if with_files && let Err(error) = servers.forget_files(&known) {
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
