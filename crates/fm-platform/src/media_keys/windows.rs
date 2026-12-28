//! The System Media Transport Controls of Windows 10 and 11.

use std::io;

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Foundation::{TimeSpan, TypedEventHandler};
use windows::Media::{
    MediaPlaybackStatus, MediaPlaybackType, PlaybackPositionChangeRequestedEventArgs,
    SystemMediaTransportControls, SystemMediaTransportControlsButton as Button,
    SystemMediaTransportControlsButtonPressedEventArgs,
    SystemMediaTransportControlsTimelineProperties,
};
use windows::Storage::Streams::{
    DataWriter, InMemoryRandomAccessStream, RandomAccessStreamReference,
};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::ISystemMediaTransportControlsInterop;
use windows::core::{HSTRING, Ref, Result};
use winit::window::Window;

use super::{MediaKey, NowPlaying};
use crate::{EventSink, PlatformEvent};

/// Of the keys for going back and forth, in seconds.
const STEP: f64 = 10.0;

pub struct Cover(RandomAccessStreamReference);

impl Cover {
    /// Waits for the system, so not on the thread of the event loop.
    pub fn new(png: Vec<u8>) -> io::Result<Self> {
        let stream = InMemoryRandomAccessStream::new()?;
        let writer = DataWriter::CreateDataWriter(&stream)?;
        writer.WriteBytes(&png)?;
        writer.StoreAsync()?.join()?;
        // Or the writer closes the stream.
        writer.DetachStream()?;
        Ok(Self(RandomAccessStreamReference::CreateFromStream(
            &stream,
        )?))
    }
}

pub struct Panel {
    controls: SystemMediaTransportControls,
    buttons: i64,
    jumps: i64,
}

impl Panel {
    pub fn new(window: &Window, sink: EventSink) -> io::Result<Self> {
        let handle = window.window_handle().map_err(io::Error::other)?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        Ok(Self::of(HWND(handle.hwnd.get() as *mut _), sink)?)
    }

    pub(super) fn of(window: HWND, sink: EventSink) -> Result<Self> {
        let interop = windows::core::factory::<
            SystemMediaTransportControls,
            ISystemMediaTransportControlsInterop,
        >()?;
        // SAFETY: the window belongs to this thread. A dead one gives an error.
        let controls: SystemMediaTransportControls = unsafe { interop.GetForWindow(window) }?;
        let press = sink.clone();
        let buttons = controls.ButtonPressed(&TypedEventHandler::new(
            move |_, event: Ref<'_, SystemMediaTransportControlsButtonPressedEventArgs>| {
                if let Some(key) = key(event.ok()?.Button()?) {
                    press(PlatformEvent::MediaKey(key));
                }
                Ok(())
            },
        ))?;
        let jumps = controls.PlaybackPositionChangeRequested(&TypedEventHandler::new(
            move |_, event: Ref<'_, PlaybackPositionChangeRequestedEventArgs>| {
                let to = event.ok()?.RequestedPlaybackPosition()?;
                sink(PlatformEvent::MediaKey(MediaKey::SeekTo(to.into())));
                Ok(())
            },
        ))?;
        let panel = Self {
            controls,
            buttons,
            jumps,
        };
        let controls = &panel.controls;
        controls.SetIsPlayEnabled(true)?;
        controls.SetIsPauseEnabled(true)?;
        controls.SetIsStopEnabled(true)?;
        controls.SetIsNextEnabled(true)?;
        controls.SetIsPreviousEnabled(true)?;
        controls.SetIsFastForwardEnabled(true)?;
        controls.SetIsRewindEnabled(true)?;
        controls.SetIsEnabled(true)?;
        Ok(panel)
    }

    pub fn show(&mut self, now: &NowPlaying, is_new: bool) -> io::Result<()> {
        if is_new {
            let updater = self.controls.DisplayUpdater()?;
            // Also removes the cover of the last file.
            updater.ClearAll()?;
            if now.is_sound {
                updater.SetType(MediaPlaybackType::Music)?;
                let about = updater.MusicProperties()?;
                about.SetTitle(&HSTRING::from(&now.title))?;
                about.SetArtist(&HSTRING::from(&now.artist))?;
                about.SetAlbumTitle(&HSTRING::from(&now.album))?;
            } else {
                updater.SetType(MediaPlaybackType::Video)?;
                let about = updater.VideoProperties()?;
                about.SetTitle(&HSTRING::from(&now.title))?;
                about.SetSubtitle(&HSTRING::from(&now.artist))?;
            }
            updater.Update()?;
        }
        self.controls.SetPlaybackStatus(if now.is_playing {
            MediaPlaybackStatus::Playing
        } else {
            MediaPlaybackStatus::Paused
        })?;
        self.controls.SetPlaybackRate(now.speed)?;
        let timeline = SystemMediaTransportControlsTimelineProperties::new()?;
        let length = TimeSpan::from(now.length.unwrap_or_default());
        timeline.SetEndTime(length)?;
        timeline.SetMaxSeekTime(length)?;
        timeline.SetPosition(now.position.into())?;
        self.controls.UpdateTimelineProperties(&timeline)?;
        Ok(())
    }

    pub fn set_cover(&mut self, cover: Option<Cover>) -> io::Result<()> {
        let Some(cover) = cover else {
            // It went with the last file.
            return Ok(());
        };
        let updater = self.controls.DisplayUpdater()?;
        updater.SetThumbnail(&cover.0)?;
        updater.Update()?;
        Ok(())
    }
}

impl Drop for Panel {
    fn drop(&mut self) {
        let controls = &self.controls;
        // The window can be gone already, and the panel with it.
        let _ = controls.RemoveButtonPressed(self.buttons);
        let _ = controls.RemovePlaybackPositionChangeRequested(self.jumps);
        let _ = controls.SetIsEnabled(false);
    }
}

fn key(button: Button) -> Option<MediaKey> {
    Some(match button {
        Button::Play => MediaKey::Play,
        Button::Pause => MediaKey::Pause,
        Button::Stop => MediaKey::Stop,
        Button::Next => MediaKey::Next,
        Button::Previous => MediaKey::Previous,
        Button::FastForward => MediaKey::SeekBy(STEP),
        Button::Rewind => MediaKey::SeekBy(-STEP),
        _ => return None,
    })
}
