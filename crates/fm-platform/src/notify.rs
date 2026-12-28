//! Messages of the system about something that has ended while nobody looked at the window.

use std::io;

/// Shows a message. The system can take a while, so call it on a thread of its own.
pub fn notify(title: &str, text: &str) -> io::Result<()> {
    system::notify(title, text)
}

#[cfg(windows)]
mod system {
    use std::io;

    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::core::HSTRING;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegSetKeyValueW};
    use windows_sys::w;

    const PROGRAM: &str = "FastMedia";

    pub fn notify(title: &str, text: &str) -> io::Result<()> {
        register()?;
        show(title, text).map_err(io::Error::other)
    }

    /// A program without an installer has to say its name first.
    fn register() -> io::Result<()> {
        let name: Vec<u16> = PROGRAM.encode_utf16().chain([0]).collect();
        // SAFETY: all texts end with a zero, and the length is that of the data in bytes.
        let error = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Classes\\AppUserModelId\\FastMedia"),
                w!("DisplayName"),
                REG_SZ,
                name.as_ptr().cast(),
                size_of_val(&name[..]) as u32,
            )
        };
        match error {
            0 => Ok(()),
            error => Err(io::Error::from_raw_os_error(error.cast_signed())),
        }
    }

    fn show(title: &str, text: &str) -> windows::core::Result<()> {
        let document = XmlDocument::new()?;
        document.LoadXml(&HSTRING::from(
            "<toast><visual><binding template=\"ToastGeneric\"><text/><text/></binding></visual></toast>",
        ))?;
        let places = document.GetElementsByTagName(&HSTRING::from("text"))?;
        for (index, line) in [title, text].into_iter().enumerate() {
            // As text and not as part of the document, since a name can hold anything.
            let line = document.CreateTextNode(&HSTRING::from(line))?;
            places.Item(index as u32)?.AppendChild(&line)?;
        }
        let toast = ToastNotification::CreateToastNotification(&document)?;
        let program = HSTRING::from(PROGRAM);
        ToastNotificationManager::CreateToastNotifierWithId(&program)?.Show(&toast)
    }
}

#[cfg(target_os = "macos")]
mod system {
    use std::io;
    use std::process::{Command, Stdio};

    /// The system lets only signed programs do it themselves.
    pub fn notify(title: &str, text: &str) -> io::Result<()> {
        let done = Command::new("/usr/bin/osascript")
            .args(["-e", "on run argv"])
            .args([
                "-e",
                "display notification (item 2 of argv) with title (item 1 of argv)",
            ])
            .args(["-e", "end run", "--", title, text])
            .stdin(Stdio::null())
            .output()?;
        if done.status.success() {
            return Ok(());
        }
        let error = String::from_utf8_lossy(&done.stderr);
        Err(io::Error::other(error.trim().to_owned()))
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod system {
    use std::collections::HashMap;
    use std::io;
    use std::time::Duration;

    use zbus::{Variant, connection};

    pub fn notify(title: &str, text: &str) -> io::Result<()> {
        zbus::block_on(tell(title, text)).map_err(io::Error::other)
    }

    async fn tell(title: &str, text: &str) -> zbus::Result<()> {
        let session = connection::Builder::session().method_timeout(Duration::from_secs(5));
        let bus = session.build().await?;
        let name = "org.freedesktop.Notifications";
        let path = "/org/freedesktop/Notifications";
        // Some desktops read marks in the text.
        let text = text.replace('&', "&amp;").replace('<', "&lt;");
        let (actions, hints) = (Vec::<&str>::new(), HashMap::<&str, Variant<'_>>::new());
        let body = (
            "FastMedia",
            0_u32,
            "",
            title,
            &*text,
            actions,
            hints,
            -1_i32,
        );
        bus.call_method(Some(name), path, Some(name), "Notify", &body)
            .await?;
        bus.close().await
    }
}
