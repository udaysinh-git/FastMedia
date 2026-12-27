//! Focus for a window that exists already, with the time of the click that asked for it.
//!
//! See "Startup Notification Protocol" and `_NET_ACTIVE_WINDOW` of the freedesktop specifications.

use std::thread;

use x11rb::connection::Connection;
use x11rb::errors::ReplyOrIdError;
use x11rb::protocol::xproto::{
    ClientMessageEvent, ConnectionExt, CreateWindowAux, EventMask, WindowClass,
};
use x11rb::rust_connection::RustConnection;

/// On a connection and a thread of its own, since the server may take a while to answer.
pub fn raise(window: u32, token: String) {
    let raised = thread::Builder::new().name("raise".into()).spawn(move || {
        if let Err(error) = ask(window, &token) {
            tracing::debug!(%error, "the window does not come to the front");
        }
    });
    if let Err(error) = raised {
        tracing::debug!(%error, "the window does not come to the front");
    }
}

fn ask(window: u32, token: &str) -> Result<(), Box<dyn std::error::Error>> {
    let (connection, screen) = x11rb::connect(None)?;
    let root = connection.setup().roots[screen].root;
    let atom = connection
        .intern_atom(false, b"_NET_ACTIVE_WINDOW")?
        .reply()?
        .atom;
    let time = time_of(token).unwrap_or(x11rb::CURRENT_TIME);
    // 1 stands for a program, in contrast to a taskbar.
    let event = ClientMessageEvent::new(32, window, atom, [1, time, 0, 0, 0]);
    let mask = EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY;
    connection.send_event(false, root, mask, event)?.check()?;
    end_startup(&connection, screen, token)?;
    // Closing the connection drops what the server has not read.
    connection.get_input_focus()?.reply()?;
    Ok(())
}

/// The process that has the token never shows a window. This ends the busy pointer.
fn end_startup(
    connection: &RustConnection,
    screen: usize,
    token: &str,
) -> Result<(), ReplyOrIdError> {
    let begin = connection.intern_atom(false, b"_NET_STARTUP_INFO_BEGIN")?;
    let more = connection.intern_atom(false, b"_NET_STARTUP_INFO")?;
    let (begin, more) = (begin.reply()?.atom, more.reply()?.atom);
    let root = connection.setup().roots[screen].root;
    let sender = connection.generate_id()?;
    connection.create_window(
        x11rb::COPY_DEPTH_FROM_PARENT,
        sender,
        root,
        -100,
        -100,
        1,
        1,
        0,
        WindowClass::INPUT_OUTPUT,
        x11rb::COPY_FROM_PARENT,
        &CreateWindowAux::new().override_redirect(1),
    )?;
    for (index, part) in end_message(token).chunks(20).enumerate() {
        let mut data = [0; 20];
        data[..part.len()].copy_from_slice(part);
        let kind = if index == 0 { begin } else { more };
        let event = ClientMessageEvent::new(8, sender, kind, data);
        connection.send_event(false, root, EventMask::PROPERTY_CHANGE, event)?;
    }
    connection.destroy_window(sender)?;
    Ok(())
}

/// Ends with a zero byte.
fn end_message(token: &str) -> Vec<u8> {
    let quoted = token.replace('\\', "\\\\").replace('"', "\\\"");
    format!("remove: ID=\"{quoted}\"\0").into_bytes()
}

/// Launchers put the time of the click at the end: `name_TIME123`.
fn time_of(token: &str) -> Option<u32> {
    token.rsplit_once("_TIME")?.1.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_holds_the_time_of_the_click() {
        assert_eq!(time_of("host-12_TIME345678"), Some(345_678));
        assert_eq!(time_of("a_TIME1_TIME2"), Some(2));
        assert_eq!(time_of("host-12"), None);
        assert_eq!(time_of("host_TIMEx"), None);
    }

    #[test]
    fn the_end_of_the_startup_quotes_the_token() {
        assert_eq!(end_message("a\"b"), b"remove: ID=\"a\\\"b\"\0");
    }
}
