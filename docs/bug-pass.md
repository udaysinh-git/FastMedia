# Bug pass

The open rows of [bugs.md](../bugs.md), in batches that one developer can fix in one session. The order follows what a user on Windows notices first. Batches of one group do not share a file unless a note says so. The full text of a row is in `bugs.md`, and a row that is fixed is closed there and not here.

## 1. Files, data, crashes and hangs

### 1.1 Ending the program and errors at the start

Files: `fm-shell`: `shutdown.rs`, `open.rs`, `event_loop.rs`, `startup.rs`, `commands/media/clip.rs`, `viewer/tools/save.rs`; `apps/fastmedia/src/main.rs`; `fm-platform`.

- 415: A picture that is still being saved is lost when the program ends.
- 162: Opening another file from outside replaces a film or a picture with changes.
- 41: An error at the start of a Windows release build shows nothing, and no log is written.

### 1.2 Decoders inside the program

Files: `fm-decode`, `fm-isolate`, `fm-engine/src/runtime.rs`, `fm-engine/src/thumbs/mod.rs`, `apps/fm-worker`, `fm-core/src/cancel.rs`, `xtask/src/package.rs`.

- 417: Every decoder runs inside the program.
- 120: `image-webp` 0.2.5 decodes a lossy picture in one call that never asks for more input, so a cancelled or late WebP decode runs to its end.
- 297: The PDF library cannot be stopped.
- 185: A decoder that ignores its deadline keeps its thumbnail thread for ever.
- 271: TIFF, OpenEXR and SVG files cannot be cancelled in the middle of the decode, only before and after.
- 26: `Cancel::on_cancel` in `crates/fm-core/src/cancel.rs` has no way to take a callback back.

### 1.3 What saving a picture leaves out

Files: `fm-engine/src/edit`, `fm-shell/src/viewer/tools/crop.rs`.

- 405: A crop or a small turn of a JPEG compresses it again and turns its colours into sRGB, so a picture with a wide range of colours loses some.
- 409: The pointer does not change its shape over the handles of the crop frame, and `Ctrl+C` copies the whole picture while a crop is not saved.

### 1.4 Copies, trash and the watched folder

Files: `fm-engine/src/ops`, `fm-engine/src/core/watch.rs`, `fm-shell/src/files`, `fm-vfs/src/list.rs`. `ops` belongs to pull request 45 and `files` to 47 and 48 until they are merged.

- 378: On Windows an open folder is held by the program while it is watched.
- 366: A file above 64 MB that is copied on Windows, any file on Linux, and any file that goes to another drive on macOS loses what is stored beside its contents: extended attributes, other streams, the owner.
- 369: A file that was replaced on a drive without a trash cannot come back with Undo.
- 341: On Windows a folder gets its new name after a check that the name is free, since `fm-engine` may not use unsafe code to do both in one step.
- 382: A file that another program renames while its folder is being listed can count as a new one, and loses the focus and the selection.

### 1.5 Films that end the program

Files: `fm-video/src/player`. Pull request 46 fixes it.

- 410: mpv can end the program with an assertion while a large film plays in a smaller window.

## 2. Wrong results in everyday use

### 2.1 Window, pointer and keys

Files: `fm-shell`: `window.rs`, `input/`, `media.rs`, `present.rs`, `viewer/mod.rs`; `fm-platform`. `window.rs` is shared with pull requests 30, 46 and 48. Row 142 is fixed except for the arrows.

- 178: `state.full_screen` in `fm-shell` follows our own command only.
- 164: Full screen is not kept over a restart.
- 40: When no picture is ready, `turn` in `crates/fm-shell/src/event_loop.rs` calls `set_visible(true)` before `paint_canvas`, so the system background can flash for a moment. 01 section 2.2 rule 5 wants the window to appear painted in the canvas colour.
- 145: A touch does not move the pointer, so `Interface` in `crates/fm-shell/src/window.rs` does not know that a finger is over a panel.
- 144: `PointerKind::Scroll` and `Pinch` in `crates/fm-shell/src/media.rs` do not tell when the fingers touch and leave.
- 200: Dragging a video that fits the window does not move the window, as it does with a picture.
- 142: The arrows move to the next picture while a button has the focus.
- 288: In full screen and with a hidden title strip, the menu with the ways out is only in the strip that the upper edge calls.
- 389: A click beside the path opens the field only in the first 160 points after it.
- 254: Where the system takes the pointer in the title strip, a filmstrip that was opened by the pointer leaves after 300 ms, although the strip is within 24 px of it.
- 161: `Openings` in `crates/fm-shell/src/open.rs` looks every 10 ms whether the first picture has been presented, for at most 2 s, because the loop tells nobody.

### 2.2 Thumbnails that are missing or old

Files: `fm-engine/src/thumbs`, `fm-engine/src/media_thumbs.rs`, `fm-cache`, `fm-shell/src/media_thumbs.rs`. `thumbs/job.rs`, `known.rs` and `stored.rs` belong to pull request 32.

- 184: Files that are only in the cloud get no thumbnail until a refresh.
- 321: The thumbnails of deleted, renamed and moved files stay in the store until their folder makes room for others.
- 322: Two programs at the same time: only the first one writes thumbnails.
- 187: The filmstrip and the grid with other bucket sizes make their textures anew from the store.
- 305: A folder without pictures and a song without a cover are looked at again after each start, because the store does not keep that there is nothing.
- 381: The tile of a folder with more than 512 entries, or 256 on a server, is made from the first ones that the place names.
- 355: A new size limit for thumbnails counts from the next start, because the running store holds the lock of its folder.
- 306: A model above 200 MB or 20 million triangles keeps the plate.
- 195: A cell takes the shape of its picture when the thumbnail arrives.

### 2.3 Colours of pictures

Files: `fm-color`, `fm-canvas`, `fm-gpu`, `fm-scene`, `fm-platform`, `fm-decode/src/jpeg.rs`.

- 21: CMYK JPEGs become RGB by the fixed rule of `zune-jpeg`, and their profile is dropped, so their colours are only approximate.
- 128: HDR pictures reach the canvas in linear floats above 1.0, and `image.wgsl` cuts them off at the display white, since the roll-off of 02 section 5 (task C3) does not exist.
- 129: The profile of the monitor is not read on Windows and X11 (task C2).
- 373: `image.use_profiles` counts for files that are opened next.
- 182: Thumbnails are always sRGB. Display P3 and other wide pictures lose their strongest colours in the grid, so a morph can show a small change of colour.
- 113: `media.wgsl` draws neither the gain map, the eye layout nor the adjustments of a `MediaQuad`, and PQ pictures are cut off at the display white without tone mapping.
- 130: The engine uploads the stage `Preview` without mips (`mips: key.stage != SurfaceStage::Preview` in `crates/fm-engine/src/job.rs`).
- 131: `ColorSource::Cicp` with primaries 10 (XYZ) and the logarithmic transfers 9 and 10 is reported as unsupported, and the picture is drawn as sRGB. No such file is known.
- 259: The histogram counts the values of the file without its colour profile, shows brightness only, and is missing for pictures with floating point values.
- 267: The gain maps of HEIC, AVIF and JPEG XL files are ignored, so their HDR part is missing.

### 2.4 Opening and flights

Files: `fm-shell/src/transition`, `fm-shell/src/viewer/morph.rs`.

- 211: A transparent picture flies without its checkerboard, which appears when it lands.
- 212: A picture that the user has turned opens as a cut and fades out on closing, because its thumbnail does not show the turn.
- 209: Songs and some films have no picture for the flight, so they open as a cut.
- 213: The title strip and the header of the browser change places in the first frame of a flight.
- 214: The browser behind an opening flight is laid out once.
- 215: The file is decoded when the item is opened.
- 391: `slideshow.fade_ms` fades through the colour around the picture.

### 2.5 Films and songs

Files: `fm-video`, `fm-shell/src/viewer/video.rs`, `film_menus`, `fm-ui/src/controller.rs`. Belongs to pull request 49, and the last ones touch the same files.

- 198: HDR video comes out of the software renderer as 8-bit SDR. Its tone mapping was not looked at.
- 197: Frames go through the software renderer of mpv, at most 1920x1080.
- 202: Resizing the window scales the last frame for 100 ms until mpv draws the new size.
- 387: `playback.copy_frame` copies the pixels as they are stored.
- 245: Tracks show their language as the code in the file (`eng`) and not as a name.
- 246: After resuming, the text says that Home starts over.
- 247: In full screen the controller comes from the lower 124 points and not from the outer 4 pixels after 80 ms, and it has no pin button.
- 249: A stalled stream does not say `Buffering 40%`.
- 337: Where a film was left belongs to its path.

### 2.6 Pictures that open wrong

Files: `fm-decode`: one file for each format. Rows 31 and 116 also touch `fm-core/src/error.rs`.

- 121: A WebP file whose header announces alpha but which has no `ALPH` chunk is refused as damaged by `image-webp`.
- 122: Not supported and reported as such: Radiance files in XYZ colours, and BMP files with an embedded JPEG or PNG or with the OS/2 compressions (Huffman and RLE24).
- 263: HEIF and AVIF sequences always repeat, whatever the file says about loops.
- 268: HEIF files whose thumbnail is a JPEG (some cameras) show no quick preview.
- 269: TIFF shows the first page only.
- 270: PSD files with a ZIP packed composite, and those saved without `Maximize compatibility`, are not shown correctly.
- 272: OpenEXR shows one layer.
- 273: SVG is drawn at the size of the window and once more with 3072 pixels on the long side.
- 31: `Limits::check_side` in `crates/fm-core/src/decode.rs` puts pixel counts into `DecodeError::TooLarge`, whose message is "needs {needed} bytes, {allowed} are allowed" (`error.rs`).
- 116: `DecodeError` has no kind for a GPU that refuses a picture.
- 171: The page for a damaged picture shows the reason in the words of the decoder, for instance `I/O errors Not enough bytes, expected 4096 but found 17`.

### 2.7 Lists and names

Files: `fm-vfs`, `fm-core`.

- 136: A file opened by its short Windows name (`LONGNA~1.JPG`), or on macOS by another Unicode form of its name, is in the set twice: once as it was opened and once as the folder lists it.
- 30: `crates/fm-core/src/format.rs` line 88 maps the extension `ts` to `MpegTs`, so a folder of TypeScript files is listed as videos wherever the kind comes from the name alone.
- 32: `SourceKey::new` in `crates/fm-core/src/id.rs` hashes `location.path` as it is, with the drive letter or mount point. 01 section 6.1 wants the path relative to the volume, so that thumbnails of a USB disk stay valid when its letter changes.
- 134: `EntryFlags` has no flag for a file that was opened by name.
- 135: A listing with `subfolders` reads one folder after the other. 01 section 9.1 wants four in flight, which matters on network drives.
- 137: On Linux and macOS sizes and dates come in a second pass in display order. 01 section 9.1 wants the visible rows first, but `ListRequest` does not say which rows are visible.
- 362: The Stop button beside "Including subfolders" turns subfolders off.

### 2.8 Moving models

Files: `fm-3d`, `fm-model`, `fm-shell/src/viewer/model*.rs`.

- 235: With the setting `drag_to_close` a left drag on a model may pull it out of the viewer.
- 238: Buffers and textures of a model do not count towards the GPU memory budget.
- 413: The camera frames an animated model as it rests, so parts that move far leave the window.
- 414: The timeline shows whole seconds, so a clip shorter than a second reads `0:00` at both ends, as `Walk` of `Fox.glb` does.
- 240: Transparent parts are sorted as a whole, so a part that overlaps itself can show its triangles in the wrong order.
- 251: The same scripted drag in `model.script` turns the cube further on Windows than on Linux.

### 2.9 Servers

Files: `fm-net`, `fm-vfs/src/remote*`, `fm-shell/src/places`, `fm-engine/src/remotes.rs`. Belongs to pull request 45.

- 312: `read_only` of a connection is saved and nothing obeys it yet, since nothing writes to servers.
- 313: Some settings of servers and transfers are saved and not used.
- 222: Films and songs are read ahead now, pictures only when they are asked for.
- 223: Idle connections stay open.
- 325: The server thumbnail of a film has no length, so cells of films on copyparty show none.
- 278: The grid does not mark files that are in the cache, and the cache of one place cannot be cleared.
- 310: The question about the host key of an SFTP server is asked inside the limit of 120 seconds for one request.
- 328: On servers with nothing but files, photos without a camera preview are fetched whole up to 8 MB, and larger ones get a thumbnail only when their format has a preview in the first part.
- 329: Over SFTP the sharp picture replaces the camera preview with 4 downloads at a time, only for the cells on screen.
- 333: Thumbnails over SFTP share one channel with listings and opened pictures.
- 326: The bulk route of copyparty is used only for pictures.
- 380: Folders on servers are not watched.

### 2.10 Sidebar and drives

Files: `fm-shell/src/sidebar.rs`, `fm-shell/src/places/local.rs`, `fm-platform/src/drives.rs`. Belongs to pull request 30.

- 279: Drives and volumes are read when the program starts, so a drive that is plugged in later is missing until the next start.
- 276: The sidebar has no folder tree, and its rows cannot be pinned, reordered or reached with the arrow keys.

## 3. Missing pieces of features that exist

### 3.1 Error pages, notices and status line

Files: `fm-shell/src/viewer/page.rs`, `overlay.rs`, `fm-shell/src/commands/media/nav_folder.rs`. Pull request 47 shows the progress of row 368.

- 165: `default_keys.toml` binds `nav.next_folder` and `nav.previous_folder`, which do not exist yet.
- 166: The status line in full screen has no date and no exposure.
- 167: The page for a file that does not open has none of the actions `Open in another app` and `Show in file manager`, since these commands come in M2.
- 368: The viewer does not show the progress of a copy, only the notice at the end.

### 3.2 Info and tools panel

Files: `fm-shell/src/info.rs`, `fm-meta`, `fm-ui/src/edge.rs`.

- 256: Photo data inside archives and of HEIC, AVIF and JPEG XL is not shown, and neither is XMP and IPTC.
- 258: The groups for HDR, the output in use, the map link, the video path, dropped frames and the texture memory and frame time of models are missing.
- 253: The info panel is always 320 wide.
- 317: `film_still` returns the codec of a film, but `MediaPicture` has no field for it, so the info panel does not get it.
- 260: The tools panel has no resize and adjust.

### 3.3 Settings page

Files: `fm-shell/src/settings`, `fm-config`.

- 374: 95 of the 232 settings still say "not in use yet", most of them because the feature is not built.
- 354: The page does not mark a chosen folder or file that is gone, because nothing asks the disk for it outside of the interface thread.
- 356: The rows of docs/research/10-settings.md that are actions (Clear thumbnails, Restart, Default program, saved servers) are not on the page.
- 403: A line of `keys.toml` with an unknown command or key is only in the log.
- 302: A slider with stops cannot be typed into.
- 335: There is no setting of its own that says what is remembered about a server.

### 3.4 Player menus and queue

Files: `fm-shell/src/viewer/film_menus`, `queue.rs`, `slideshow.rs`, `fm-shell/src/browser/audio_bar.rs`.

- 203: `playback.show_progress` and `playback.lyrics` have keys and do nothing.
- 243: The timeline shows no preview picture under the pointer, only the time and the chapter.
- 244: The film menus have no output device, no slider for speed and no second subtitle track.
- 393: The music bar in the browser shows a note in place of the cover.
- 394: Files dropped on a song open in its place.
- 395: The list beside the cover shows file names for songs on a server until they play, since tags are read from local files only.
- 392: A slideshow shows the page of a comic or PDF that was open and then goes to the next file.

### 3.5 Documents

Files: `fm-decode/src/document`, `fm-shell/src/viewer/document.rs`.

- 300: The page that a file was left at is known until the window closes and is not saved.
- 293: A page of a solid RAR or 7z archive needs all pages before it unpacked.
- 295: PDF pages are drawn with up to 288 dpi and 6144 pixels on the long side.
- 296: The PDF library does not draw isolated and knockout transparency groups, and Chinese, Japanese and Korean text without an embedded font is missing.
- 298: The RAR samples hold their pictures uncompressed, because only WinRAR may compress.
- 299: ZIP entries with a method other than stored and deflate are not read.
- 294: On servers, ZIP needs its directory and one entry, TAR a read of every header, solid RAR and 7z the part up to the page, and PDF the whole file.

### 3.6 Browser

Files: `fm-shell/src/browser`. Pull request 48 fixes row 216.

- 216: Space opens the viewer and not a quick look.
- 192: A trackpad with Ctrl does not change the cell size, only a wheel with notches does.
- 194: Letters jump to a name by a search through all names on the interface thread, as does the return to a folder.

### 3.7 Drop and dialogs

Files: `fm-shell/src/window.rs`, `fm-shell/src/places/pick.rs`.

- 286: Nothing on the window shows that it takes dropped files.
- 284: The dialog of the system does not know the window it belongs to, so it can go behind it.

### 3.8 Animated pictures

Files: `fm-canvas/src/anim.rs`, `fm-decode/src/anim`.

- 262: An animation whose frames need more than 128 MiB together is decoded again on every loop.

## 4. Polish and speed

### 4.1 Start

Files: `fm-gpu/src/context.rs`, `fm-shell/src/startup.rs`, `fm-core/src/timeline.rs`. Row 36 is fixed except for storing the backend.

- 36: The backend that worked is not stored, so each start looks at all of them.
- 109: The first start on a computer is slow, most of it before `device_ready`.
- 98: After `device_ready` the first present takes another 380 to 510 ms on the first macOS start (50 to 230 ms later), 52 to 59 ms on the first Windows start and 66 to 106 ms on the first Linux start.
- 77: The timing file has no mark for the present of the sharp picture.
- 34: `Timeline::global` in `crates/fm-core/src/timeline.rs` starts at the first call in `main`.
- 160: On the Windows runner a second start of `fastmedia` takes 80 ms from its spawn to its end, against 5 ms on Linux and 16 ms on macOS (`handoff.txt` in the gallery artifacts of CI run 52140241296). 01 section 2.5 allows 15 ms.
- 23: `PixelStorage` clears its memory before the decoder overwrites it, since safe Rust has no fallible zeroed allocation.

### 4.2 Memory and threads of the engine

Files: `fm-engine`, `fm-gpu`.

- 115: The threads of the general pool run at normal priority. 01 section 4.5 wants them below it, but the standard library has no call for that and `fm-engine` may not use unsafe code.
- 117: The measured speed of each decoder is lost at the end of the program.
- 112: The texture budget is 256 MiB on macOS whatever the machine has, because reading `recommendedMaxWorkingSetSize` needs `objc2-metal` in `fm-gpu`.
- 323: A page of thumbnails has room for 256, 64 or 16 pictures and takes 6.5 MB, also for a single one.
- 359: A warm open wakes the interface 3 to 6 times for 2 or 3 frames.
- 127: A panel with a `media_slot` is painted again after each pass of egui, because two paint callbacks cannot be compared.
- 358: Nothing measures how much thumbnails delay an opened picture.
- 397: Work ahead does not look at the load of other programs or at programs that fill the screen.

### 4.3 Windows package

Files: `xtask`, `packaging/windows`.

- 384: The program has no AppUserModelID, so the media panel of Windows can show it as an unknown app.
- 150: The packages have no licences of the bundled fonts.
- 9: The packages hold only `fastmedia`.
- 10: There is no final app icon.
- 11: The application id is still open (plan section 17).
- 52: `xtask/src/package.rs` links the C runtime statically through `target.'cfg(windows)'.rustflags`.
- 318: The libraries of FFmpeg add 52 MB to the Windows zip, since the full build has all encoders.

### 4.4 Text and theme

Files: `fm-ui`.

- 151: `crates/fm-ui/src/text/bidi.rs` puts the words of names in Arabic and Hebrew in the right order, because egui 0.38 does not.
- 152: The fallback font is chosen per character.
- 153: The kit has no format for dates, and `file_size` knows the decimal mark of the translation only, not the region of the system.
- 155: epaint draws the edge of a shadow in one linear step and folds it when the blur is higher than the plate.
- 159: `taskbar.rs` looks for a hidden taskbar only on a monitor where nothing reserves space.

### 4.5 Measure or try by hand on Windows

Files: no files.

- 156: Check the window frame by hand on Windows 10 and 11.
- 158: winit adds the height of the caption to every inner size.
- 170: Check trackpad, held keys, double click and the hidden strip by hand.
- 208: Nobody has seen the flight on a real screen.
- 210: `viewer.drag_to_close` is off.
- 125: Measure the input delay while dragging, with `FASTMEDIA_FRAME_LOG`.
- 126: Measure frames while the border of the window is dragged.
- 204: Real sound output, sound files, turned videos and a lost GPU device during a film are not covered by a test.
- 336: A sound device that is unplugged while a film plays, and one that comes back, are only tested with a device name that no computer has, since the runners have no sound devices.
- 315: Tests feed FFmpeg only films that were made with its own encoders, and a clip that was cut and overwritten.
- 316: On Windows, FFmpeg makes a still of a 1080p film in H.264 or HEVC in about 20 ms on the CI runner, 2 times faster than libmpv.
- 349: Check by hand, since CI cannot press buttons in a dialog of the system: "Open with" in the menu of the browser.
- 350: Windows: Explorer opens a folder that it has never shown before without selecting the file, and selects it from the second time on.
- 365: Copying between FastMedia and the file managers is only partly checked.
- 383: The media keys, the media panel, the screen that stays on and the wallpaper are compiled on the three systems, and only their small parts are tested.
- 390: Nobody has tried the Tab key in the path field, the menus behind the carets and the middle click by hand.
- 265: The RAW samples in `corpus` are containers built by `make.py`.
- 266: HEIC was tested with one file from libheif.
- 314: The key store is tried in CI on Windows and macOS through `fm-net`, not through the dialog.
- 399: Thumbnails ahead for folders on servers were never tried against a real server.
- 401: The first visit to a folder read ahead misses a target on each system.
- 404: A film that fills the window is drawn once a second without a GPU.
- 411: With thumbnails on all processors the first picture of a folder that is not in the store comes up to 0.2 s later on the runners, which have 2 cores and draw in software (Windows, folder of mixed pictures: about 0.50 s and not 0.33 in runs 52238229359 and 52238046867).
- 375: Cold thumbnails miss some targets on the runners.
- 327: The proxy of the timing test adds round trips, but limits no bandwidth and has no slow start.

## 5. Linux and macOS only

### 5.1 Linux

Files: `fm-platform/src/linux`, `packaging/linux`, `fm-engine/src/ops`.

- 364: On Linux the files on the clipboard are gone when FastMedia ends, unless a clipboard manager runs.
- 68: winit loads `libxkbcommon-x11.so.0` at run time and panics when it is missing on an X11 desktop.
- 174: Check the window frame by hand on GNOME, KDE and X11.
- 175: Where the compositor draws no decorations (GNOME on Wayland), the window has neither a shadow nor the 8 px round corners of the UI spec.
- 176: A finger cannot drag the strip or the borders on Wayland. winit 0.30 starts a move only with the serial of a mouse button.
- 177: On X11 a right click on our strip does nothing, since `show_window_menu` of winit 0.30 is for Wayland and Windows only.
- 196: Only the Windows package contains libmpv.
- 227: Without a key store (Linux without a secret service) passwords last only for the session.
- 285: On Linux without a desktop portal `Open files` may do nothing and says nothing.
- 339: Undo on Linux cannot bring back a folder that went to a trash on another drive.
- 357: On the Linux runner a warm open waits about 180 ms in the present of one frame, in which the program itself has worked for 7 ms.
- 363: Linux and macOS file managers do not learn that files were cut.
- 379: On Linux only the first 512 folders inside the open one are watched for changes to their tiles, and a large tree with subfolders shown can use up the inotify watches of the user.
- 385: On Linux `Ctrl+C` in the viewer puts only the file on the clipboard, since one program can offer one kind of contents there.
- 386: On Linux the portal of the desktop decides how a wallpaper lies on the screens and on which of them.
- 388: On Linux a folder whose name is not valid UTF-8 is not kept in the last folders.
- 398: On Linux the threads that make thumbnails ahead only have a nice value of 15.
- 50: `packaging/linux/appimage.sh` has the x86_64 tool, runtime and `ARCH` written in.
- 408: On Linux and macOS a saved file belongs to the user who saves it, and on Linux it loses its extended attributes.

### 5.2 macOS

Files: `fm-platform/src/macos`, `packaging/macos`. The last three are also about Linux.

- 91: On macOS the first frame is never drawn before the window appears.
- 173: Check the window frame by hand on macOS.
- 179: Files from Finder come as Apple events while the event loop starts, after the arguments have been read.
- 287: On macOS an empty window waits half a second for the files of a double click before the browser appears.
- 340: Undo on macOS moves files out of `~/.Trash`.
- 367: A copy on the same macOS drive cannot be stopped inside one file.
- 169: Reduced motion of the system is not read on Linux and macOS.
- 257: Dates do not follow the format of the system.
- 372: `System` for contrast and the double click time follow Windows only.

## 6. Tests, CI and documents

### 6.1 Tests that fail now and then

Files: `tests` of `fm-shell`, `fm-engine`, `apps/fastmedia`, `.github/*.script`. Row 396 belongs to pull request 46.

- 147: A window test waited 60 s for the first pass of egui, once on Windows.
- 342: Two tests of thumbnails on servers failed once on macOS.
- 352: `a_folder_is_measured_cold_and_warm` in `bench.rs` failed again after the fix of row 324, on macOS in run 52219530063: the warm run counted 3 thumbnails and not 2.
- 360: `later_screens_come_many_at_a_time_before_anybody_looks` asked for 128 pictures one by one and not 120, once on Windows in run 52219931429.
- 370: A start test ended with a segmentation fault once on Linux.
- 396: `menu.script` failed on Windows in runs 52219279436 and 52249909055 (main): "line 67: Menu is Some("closed") and not "open"". The two runs after the first one passed.
- 412: The Windows smoke job stopped once while films were drawn without a GPU.
- 416: `film-picture.script` failed once on Windows in run 52258839271: line 10, the bars were not cut within 20 s.

### 6.2 CI and gaps in the tests

Files: `.github`, `xtask`, `Cargo.toml`.

- 48: `ci-ok` is green for a push of documents after a red code commit.
- 12: `package.yml` checks the structure of the dmg and the AppImage but starts only the Windows packages.
- 13: On `main`, `package.yml` runs only when its own files, `packaging/` or `xtask/` change.
- 14: The Linux job uses the lavapipe of Ubuntu's `mesa-vulkan-drivers`, so its version is not pinned.
- 49: The Linux container in `package.yml` is `ubuntu:22.04` without a digest, while the actions are pinned to commits.
- 100: The smoke job measures the start and checks no limit.
- 106: The check for a missing file accepts a panic as the right answer.
- 16: Nothing tests `WindowSurface` against a real window yet: resize, occlusion, lost surfaces, HDR and Display P3 are checked by unit tests of the format choice only.
- 154: The Linux runner of CI has no fonts for Hindi, Tamil, Thai, Chinese, Japanese and Korean, so `scripts` of the gallery shows boxes there.
- 347: Smoke scripts cannot press keys, so CI opens the viewer menu by a right click and by its command, and types nothing into the go to field.
- 376: The bench does not fail, but stops a folder as soon as each file shows something.
- 123: The decoder bench has no numbers, and nothing runs it.
- 5: The Cargo lints `unused_dependencies` and `unused_workspace_dependencies` are off, because the manifests are ahead of the code.
- 7: With every crate of the plan in one graph, `windows-sys`, `windows`, `rustix` and `objc2` exist in more than one version.
- 107: AccessKit is not connected to the window.
- 163: `interprocess` is still in the root `Cargo.toml` and in 01 section 2.5 and 03 section 12, but nothing uses it: `fm-instance` has its own pipe and socket.
- 17: The `shader-reload` and `gpu-trace` features of `fm-gpu` exist but do nothing.
- 275: The features `avif`, `jxl`, `tiff`, `exr`, `extra-formats` and `heic-rust` of `fm-decode` do nothing: every decoder is always built in.

### 6.3 Plan and studies

Files: `docs/architecture`.

- 1: Section 12 names a Cargo profile `package`, which Cargo reserves.
- 2: Section 13 pins `Swatinem/rust-cache` to 2201cc58, the hash of the tag object.
- 53: The size from which pictures are tiled differs between the studies.
- 54: The delay before the full decode differs between the studies.
- 55: The time for the first preview differs between the studies.
- 56: The timing of compare mode is undecided.
- 57: The studies disagree on where a fitted picture is reduced.
- 58: 01 sections 7 and 16 still have a tile border of 2 px. 03 section 14 and `fm_core::TILE_BORDER` use 4 px.
- 59: The studies disagree on the GPU memory budget.
- 60: The studies disagree on how many frames of an animation are decoded ahead.
- 180: The plan names a delegate and a crate for macOS that are not used.
- 228: The plan differs from the code about `Storage`, connections and the key store.

## Feature requests

These rows ask for something new.

- 22: `DecodeCtx::progress` is never called.
- 188: List view and preview pane of the browser.
- 190: Drag files out of the grid.
- 220: SFTP uses key files only.
- 225: A start with the address of a server always gets its own process, since `FASTMEDIA_PASSWORD` belongs to one process.
- 229: The key store uses `keyring-core` with one store crate for each system, since `keyring` 4.2 brings a zbus with RUSTSEC-2026-0724.
- 231: The ground grid has no label for the size of its squares.
- 232: Reflections come from a computed studio.
- 233: glTF animation, skins and morph targets are skipped with a log line, and so are primitives with Draco or meshopt data and KTX2 textures.
- 234: The wireframe needs lines from the GPU. It does nothing on OpenGL.
- 237: Models have no thumbnail and no flight between grid and viewer.
- 239: Bump maps with heights and separate opacity maps of MTL files are ignored, and FBX files are not opened.
- 250: Songs have no waveform and no lyrics.
- 264: RAW files show the JPEG of the camera.
- 274: KTX2 with Basis, ETC2 or ASTC, DDS with rare formats, and mip levels, cube sides and slices are not supported.
- 289: Comics and PDF show one page at a time.
- 290: Reading from right to left is not built, so manga turns its pages the western way.
- 291: Pages do not follow each other in one long strip, which webtoons need.
- 292: Archives and PDF files with a password say so, and nothing asks for the password.
- 303: Films, songs and models on servers have no thumbnails, because their libraries want a path on a local disk.
- 311: The connection form has no button that finds out by itself whether a host speaks copyparty or SFTP. The address decides, and a wrong choice is named in the error after a test.
- 400: A press or a rest of the pointer on a folder loads nothing before it opens, there is no button "Prepare thumbnails now", and the overlay with live numbers from document 14 does not exist.
- 402: `keys.preset` has no effect: the keys of FastStone, IrfanView and mpv are not written, and the keymap has no layer for them.
- 406: Only JPEG and PNG files can be written.
- 407: A JPEG whose last blocks are not full gets another orientation value instead of turned data.
