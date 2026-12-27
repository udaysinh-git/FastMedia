//! The menu bar.

use std::cell::RefCell;
use std::sync::{Mutex, PoisonError};

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSControlStateValueOn, NSEventModifierFlags, NSMenu, NSMenuItem,
};
use objc2_foundation::{NSDictionary, NSNumber, NSObject, NSString, NSUserDefaults, ns_string};

use crate::{EventSink, MenuItem, PlatformEvent};

static SINK: Mutex<Option<EventSink>> = Mutex::new(None);

thread_local! {
    /// What the menu bar shows, and the target of its entries, which they do not keep alive.
    static SHOWN: RefCell<Option<(Vec<MenuItem>, Retained<Target>)>> = const { RefCell::new(None) };
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses, and the class has no `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "FastMediaMenuTarget"]
    struct Target;

    impl Target {
        #[unsafe(method(run:))]
        fn run(&self, item: &NSMenuItem) {
            let command = item.representedObject();
            let Some(Ok(command)) = command.map(Retained::downcast::<NSString>) else {
                return;
            };
            let sink = SINK.lock().unwrap_or_else(PoisonError::into_inner).clone();
            if let Some(sink) = sink {
                sink(PlatformEvent::Menu(command.to_string()));
            }
        }
    }

    // SAFETY: the protocol has no further rules.
    unsafe impl NSObjectProtocol for Target {}
);

pub fn connect(sink: &EventSink) {
    *SINK.lock().unwrap_or_else(PoisonError::into_inner) = Some(sink.clone());
}

/// Does nothing when the entries are the same as before.
pub fn set_menu(items: &[MenuItem]) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let target = SHOWN.with_borrow(|shown| match shown {
        Some((before, _)) if before == items => None,
        Some((_, target)) => Some(target.clone()),
        None => Some(first(mtm)),
    });
    let Some(target) = target else { return };
    let app = NSApplication::sharedApplication(mtm);
    app.setMainMenu(Some(&menu("", items, &target, mtm)));
    SHOWN.set(Some((items.to_vec(), target)));
}

fn first(mtm: MainThreadMarker) -> Retained<Target> {
    // Otherwise the system adds its own entry for full screen to the menu "View".
    let off = NSNumber::new_bool(false);
    let off: &AnyObject = &off;
    let defaults =
        NSDictionary::from_slices(&[ns_string!("NSFullScreenMenuItemEverywhere")], &[off]);
    // SAFETY: a property list, as asked for.
    unsafe { NSUserDefaults::standardUserDefaults().registerDefaults(&defaults) };
    let target = Target::alloc(mtm).set_ivars(());
    // SAFETY: `init` of NSObject takes nothing and returns the object.
    unsafe { msg_send![super(target), init] }
}

fn menu(
    title: &str,
    items: &[MenuItem],
    target: &Target,
    mtm: MainThreadMarker,
) -> Retained<NSMenu> {
    let menu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
    // The registry knows which commands apply.
    menu.setAutoenablesItems(false);
    for item in items {
        menu.addItem(&entry(item, target, mtm));
    }
    menu
}

fn entry(item: &MenuItem, target: &Target, mtm: MainThreadMarker) -> Retained<NSMenuItem> {
    match item {
        MenuItem::Separator => NSMenuItem::separatorItem(mtm),
        MenuItem::Submenu { title, items } => {
            let entry = new(title, None, None, mtm);
            entry.setSubmenu(Some(&menu(title, items, target, mtm)));
            entry
        }
        MenuItem::Command {
            command,
            title,
            key,
            enabled,
            checked,
        } => {
            let key = key.as_deref().and_then(equivalent);
            let services = command == "system.services";
            let action = match command.strip_prefix("system.") {
                Some(_) if services => None,
                Some(name) => system_action(name),
                None => Some(sel!(run:)),
            };
            let entry = new(title, action, key, mtm);
            if services {
                let services = menu(title, &[], target, mtm);
                NSApplication::sharedApplication(mtm).setServicesMenu(Some(&services));
                entry.setSubmenu(Some(&services));
            } else if action == Some(sel!(run:)) {
                // SAFETY: the target has the method and lives in `SHOWN` as long as the menu bar.
                // The string is what the method expects.
                unsafe {
                    entry.setTarget(Some(target));
                    entry.setRepresentedObject(Some(&NSString::from_str(command)));
                }
            }
            entry.setEnabled(*enabled);
            if *checked {
                entry.setState(NSControlStateValueOn);
            }
            entry
        }
    }
}

fn new(
    title: &str,
    action: Option<Sel>,
    key: Option<(String, NSEventModifierFlags)>,
    mtm: MainThreadMarker,
) -> Retained<NSMenuItem> {
    let (key, mods) = key.unwrap_or_else(|| (String::new(), NSEventModifierFlags::empty()));
    let (title, key) = (NSString::from_str(title), NSString::from_str(&key));
    // SAFETY: each selector names a method that takes the sender only.
    let item = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(NSMenuItem::alloc(mtm), &title, action, &key)
    };
    item.setKeyEquivalentModifierMask(mods);
    item
}

/// Methods of the application and of the window in front. Without a target the system finds it.
fn system_action(name: &str) -> Option<Sel> {
    Some(match name {
        "about" => sel!(orderFrontStandardAboutPanel:),
        "hide" => sel!(hide:),
        "hide_others" => sel!(hideOtherApplications:),
        "show_all" => sel!(unhideAllApplications:),
        "minimize" => sel!(performMiniaturize:),
        "zoom" => sel!(performZoom:),
        _ => return None,
    })
}

/// The key of a menu entry from the form of `keys.toml`, where `Ctrl` is Command on macOS.
///
/// Only keys with Command. The menu bar takes its keys before any window, so a plain letter would
/// not reach a text field any more.
fn equivalent(key: &str) -> Option<(String, NSEventModifierFlags)> {
    let mut mods = NSEventModifierFlags::empty();
    let mut parts = key.split('+').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            let is_command = mods.contains(NSEventModifierFlags::Command);
            return is_command
                .then(|| Some((sign(part)?.into(), mods)))
                .flatten();
        }
        mods |= match part {
            "Ctrl" => NSEventModifierFlags::Command,
            "Alt" => NSEventModifierFlags::Option,
            "Shift" => NSEventModifierFlags::Shift,
            "Meta" => NSEventModifierFlags::Control,
            _ => return None,
        };
    }
    None
}

/// See `NSEvent.h` for the private characters of keys that type nothing.
fn sign(key: &str) -> Option<char> {
    let mut chars = key.chars();
    if let (Some(sign), None) = (chars.next(), chars.next()) {
        return sign.to_lowercase().next();
    }
    if let Some(sign) = key
        .strip_prefix("Key")
        .or_else(|| key.strip_prefix("Digit"))
    {
        return sign.chars().next().map(|sign| sign.to_ascii_lowercase());
    }
    if let Some(number) = key.strip_prefix('F').and_then(|n| n.parse::<u32>().ok()) {
        return (1..=24)
            .contains(&number)
            .then(|| char::from_u32(0xf703 + number))?;
    }
    Some(match key {
        "Plus" => '+',
        "Minus" => '-',
        "Comma" => ',',
        "Period" => '.',
        "Enter" => '\r',
        "Tab" => '\t',
        "Space" => ' ',
        "Esc" => '\u{1b}',
        "Backspace" => '\u{8}',
        "Up" => '\u{f700}',
        "Down" => '\u{f701}',
        "Left" => '\u{f702}',
        "Right" => '\u{f703}',
        "Delete" => '\u{f728}',
        "Home" => '\u{f729}',
        "End" => '\u{f72b}',
        "PageUp" => '\u{f72c}',
        "PageDown" => '\u{f72d}',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_with_command_are_shown() {
        let command = NSEventModifierFlags::Command;
        let shift = NSEventModifierFlags::Shift;
        assert_eq!(equivalent("Ctrl+W"), Some(("w".into(), command)));
        let zoom = Some(("+".into(), command | shift));
        assert_eq!(equivalent("Ctrl+Shift+Plus"), zoom);
        assert_eq!(equivalent("Ctrl+KeyL"), Some(("l".into(), command)));
        assert_eq!(equivalent("Ctrl+F1"), Some(("\u{f704}".into(), command)));
        assert_eq!(equivalent("F"), None);
        assert_eq!(equivalent("Shift+Right"), None);
        assert_eq!(equivalent("Ctrl+WheelUp"), None);
        assert_eq!(equivalent(""), None);
    }
}
