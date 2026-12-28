# Settings, keys and the command palette

Status: design, December 2026. Read from the code and the documents of the repository on 28 December 2026. Nothing here is built. Sizes are logical pixels at 100%. Colours and text styles are the tokens of `docs/design/ui-spec.md`, section 11. Row numbers such as "08 row 34" point into `08-browser-gaps.md`, "bug 191" into `bugs.md`.

## 1. What exists today

- `fm-config` reads and writes `settings.toml` with ten keys: `general.open_files_in`, `appearance.theme`, `appearance.canvas`, `appearance.ui_scale`, `appearance.motion`, `appearance.motion_speed`, `viewer.fit`, `viewer.wrap_at_end`, `viewer.drag_to_close` and `image.pixel_grid`. All ten reach the windows. None has a control. `appearance.motion = "system"` counts as `on` (bug 169).
- Writing works and nobody calls it. `Settings::save`, `Keys::bind` and `Keys::reset` change only what differs, and keep comments, order and unknown keys. A broken file is never overwritten.
- The files are read once, in `Config::load` (`shell/startup.rs`). `AppWindow::configure` already takes a whole `Config` at any time, so instant changes need a sender and a new call, and no new path into the viewer. An edit in a text editor is not noticed until the next start.
- `state.toml` keeps the sidebar. It has fields for window size and GPU backend that nothing fills (bug 164). Cell size, order and hidden files are lost with the window (bug 191), and so are volume and film position (bug 201).
- `keys.toml` is applied over the defaults. Its `preset` key is parsed and then ignored. A problem in the file goes to the log, while a problem in `settings.toml` shows a notice.
- `default_keys.toml` binds `app.settings` (Ctrl+Comma, F12), `app.palette` (Ctrl+K, Ctrl+Shift+P) and `app.keys` (F1, ?). None of the three commands exists.
- The registry has 11 areas. `files` and `edit` are empty. Each command already has a title, contexts, a menu place, a state with a reason, and a `palette` flag, which is all that the palette needs. Commands that take an argument do not say which arguments make sense.
- The kit has: Button, IconButton, TextField with a label above, Select with a label above, `check`, Menu, Dialog, Notice, Message, Text, NameLabel, tooltip, and a private slider and sheet inside the controller and the edge panels.
- The kit lacks: toggle, slider for forms, segmented choice, swatches, number field, search field, file and folder field, editable list, tick list, key cap, key capture, section list and progress line. Select and TextField cannot be drawn without their label.
- Languages: only `locales/en`. `fm_ui::text::load` can load others and has no caller.

## 2. What other programs let people change

| Program | Worth taking | Left out here |
| --- | --- | --- |
| FastStone | F12 for settings, what a click does, wheel, RAW preview or full, "Auto Next Folder", delete with or without a question, saving and loading settings as a file, making a portable copy [1] | Skins, a tab for each tool |
| IrfanView | The full screen numbers, zoom lock, text on or off, full keyboard control [2] | Around 130 fixed keys that cannot be found from inside |
| XnView MP | Thumbnail store with a limit and a clear button, choice between the small picture in a file and the full one [3] | "Hidden" options that exist only in the file |
| ImageGlass 10 | A choice between instant and one by one loading, commands assigned to clicks, administrator files that lock values [4] | Locked values, until somebody asks |
| nomacs | `privateMode`, preload count, memory limit, thumbnail threads, `openDirShowFirstImage`, updates off in portable mode [5] | Values shown without units |
| qView | Very few settings: after delete, ask before delete, loop, preload, zoom step 25%, zoom at pointer [6] | Window that follows the picture as a default |
| mpv | Everything has a stable name, one line per option, files beside the program, keys in their own file [7] | Reading a text file as the only way |
| IINA | Controls hide after 2.5 s, resume on, previews for remote files off, preferred languages, history can be turned off, presets of keys that are copied before a change [8] | Two sets of seek settings |
| VLC | One instance as a visible choice, continue playback as ask, always or never, largest volume, presets for buffering [9] | A second page with thousands of raw options |
| PotPlayer | Steps for seeking, hardware decoding, preferred subtitle languages. Only weak sources were found, so this row rests on general knowledge [10] | Depth of four menus |
| Eagle | Autoplay and hover play for videos and GIFs, themes. Read through search extracts [11] | Account and library settings |
| VS Code | Search first, a mark on changed rows, `@modified`, a menu on each row with Reset and Copy ID, the same values in a file, a key editor with "Show same keybindings", source User or Default [12] | Workspace layers, extension settings |
| Wharf | Flat rows, a title and a sentence for each, "Remember view for each folder", per cache size with Clear, trusted servers with Forget, a reset that names what it does not touch | Phone subjects: mobile data, gyroscope, app lock |

Wharf's order is Appearance, Browsing, Gallery, Comics, Transfers, Music, Music and video with VR, Shows, Storage, Connections and security, About, Reset. The section list below follows it where the subjects match.

What repeats across these programs, and is missing here today: resume, after delete, question before delete, hidden files, loop, preload, zoom step, wheel, language, recent list, hardware decoding, languages of tracks and the look of subtitles.

## 3. The settings page

### Place and layout

The page takes the whole window below the title strip. It has a 200 px section list and one column of at most 720 px, together at most 920 px and centred. (The UI spec can be read as 720 px in total. That leaves no room for a description beside a control.) It lies over the browser or viewer as `Layer::Page`, so the mode, selection, scroll and zoom below stay as they are. Music goes on. A playing video pauses and stays paused.

```
+------------------------------------------------------------------------------+
| <  Settings                                                       _  []  X   | 40
+------------------------------------------------------------------------------+
|                | [Q Search settings                              ]  [...]    | 32
|  General       |                                                             |
|  Appearance    |  Browser                                    Reset section   | 28
|  Animation     |                                                             |
| [Browser     ] |  Thumbnails                                                 |
|  Viewer        |  ---------------------------------------------------------  |
|  Pictures      |  Videos                                            [ (o)]   |
|  Video, audio  |  Shows a frame of each video.                               |
|  3D            |  ---------------------------------------------------------  |
|  Documents     |  Folders                             R [Up to four      v]  |
|  Servers       |  What a folder shows of its contents.                       |
|  Files         |  ---------------------------------------------------------  |
|  Storage       |  Frame of a video                         10%  ----o-----   |
|  Privacy       |  How far into a video its thumbnail is taken.               |
|  Performance   |  ---------------------------------------------------------  |
|  Keyboard and  |                                                             |
|   mouse        |  The usual view                                             |
|  Advanced      |  Thumbnail size                          160   --o-------   |
|  About         |  The size of the pictures in the grid.                      |
+----------------+-------------------------------------------------------------+
        200                    up to 720, 24 from the list
  R = arrow-counter-clockwise, 16 px, only on changed rows
```

- Colours: list on `panel`, page on `window`. Rows lie flat with a 1 px `line` between them. There are no boxes around groups. The accent appears on the focus ring, an on toggle and the filled part of a slider, nowhere else.
- The chosen section has `pressed` behind it, radius 4, text in `body.strong`. Rows of the list are 28 px. There are no icons in the list, since 17 of them would be decoration.
- Section title in `title`, group title in `body.strong` with 24 px above and 8 px below, setting title in `body`, description in `small` and `text.secondary`, value in `figure`.
- A row is 44 px with a title only and 60 px with one line of description. A description wraps after 420 px and the row grows. Controls end at the right edge of the column and start at the same height as the title. A click on the title or description of a toggle row flips it. In other rows it gives the control the focus.
- A click in the list shows that section alone, as one scrolling column. Only search mixes sections.
- Below 760 px of window width the list goes, and a Select with the sections stands beside the search field. Below 560 px the control moves under its text.
- The page opens at the section seen last in this run. With `app.settings browser` it opens a section and with `app.settings browser.thumbs_folders` a single row, which gets the focus and a 1 px `line.strong` frame for 2 s.

### Ways in and out

| Way | Detail |
| --- | --- |
| Keys | Ctrl+Comma and F12, both bound already |
| Browser | A gear at the left of the window buttons, 28 px, and "Settings" at the end of the view menu |
| Viewer | "Settings" at the end of the right click menu and of the strip's More menu |
| Controller menus | "Subtitle settings" and "Sound settings" at the end of the Subtitles and Audio menus, each to its group |
| macOS | "Settings" in the program menu, where the system expects it |
| Palette | "Settings", and every single setting by its title |
| Out | Esc, the back arrow at the left of the title, mouse button 4, or the same key again. The first Esc clears a search that is not empty |

### Search

- The field has the focus when the page opens with a key or a click. Letters typed anywhere on the page go into it, unless a text field or a capture box has the focus.
- It looks in titles, descriptions, choices, keys and a hidden list of other words for each setting (`set-browser-thumbs-folders-words = folder icon preview cover`). English words are searched too when the program runs in another language.
- Match: every typed word has to start a word of the text. Order: title, other words, choice, description, key. A row that matches only through a choice shows that choice in its description line: "Contains: Up to four pictures".
- Results appear under the names of their sections, in page order inside each. The section list stays, greys sections without a hit and shows the number of hits in `figure` at the right of the others.
- `@changed` shows what differs from the defaults and `@restart` what waits for the next start. Both are in the `...` menu as well, because nobody guesses them.
- Nothing found: `Nothing matches "subtitel"`, a Clear button, and "Search the keys" when a command matches.

### Controls

| Control | Look and behaviour | In the kit |
| --- | --- | --- |
| Toggle | 36 x 20, radius 10, border `line.strong`, knob 14. On: `accent.fill` with the knob in `on.accent`. Moves at once, no slide. Space or Enter flips. The knob side tells the state without colour | New |
| Segments | 2 or 3 short choices in one 32 px frame, radius 4, chosen part on `pressed` with `body.strong`. Left and Right change it | New |
| Select | As in the kit, 220 px, without its label. Choices of more than 8 entries get a filter field in the menu | Extend |
| Swatches | Squares of 24 px with a 1 px `line.strong` border, 8 px apart, 2 px outline on the chosen one. The name stands at the left of the row of squares, so the choice does not rest on colour | New |
| Slider | 160 px line, 4 px high, knob 14, value at the left in `figure`. Arrows move one step, Page Up and Page Down five, Home and End the ends. A click on the value turns it into a number field. The wheel over it scrolls the page and changes nothing | Lift out of `controller.rs` |
| Slider with stops | The same with named places, for sizes that grow by doubling | New, same file |
| Number | 88 px field with its unit inside at the right. Up and Down step. Enter or leaving the field keeps the value, Esc brings back the old one | New |
| Folder, file | Path cut in the middle, "Choose" opens the dialog of the system, "Open" shows it in the file manager. A folder that is missing has the text in `danger` and stays set | New |
| Ordered list | Rows of 28 px in a 1 px frame, at most 6 before it scrolls, with Add below. Alt+Up and Alt+Down move a row, Delete removes it, drag works too | New |
| Tick list | A Select that says "4 of 4", with a check mark per entry. The menu stays open while ticking | Extend Menu |
| Action | A Button at the right of a row, for example Clear. An action with loss uses `danger.fill` in its dialog only | Exists |

States of a row:

- Changed: the reset icon stands 8 px left of the control. It keeps its 24 px of room on every row, so nothing shifts. Its tooltip names the default: "Back to 160".
- Depends on another setting: the row stays, its control is off, and the description says why: "Turn on Edge panels first".
- Set from outside (`--data-dir`, `FASTMEDIA_LIBMPV`): control off, "Set by FASTMEDIA_LIBMPV for this run".
- Feature not built yet: the row does not exist on the page. The schema knows it, so the file accepts it without a complaint.
- Right click or Shift+F10 on a row: Reset, Copy name (`browser.size`), Copy as line for the file, Show in the settings file.

### When a change applies

| Word in the tables | Meaning | What the user sees |
| --- | --- | --- |
| now | All windows, next frame | Nothing extra |
| next file | The file on screen stays as it is | "From the next file on" in `text.muted` for 4 s |
| new thumbnails | Stored ones stay | A "Make all again" button that clears the store |
| new connection | Open connections stay | "After the next connection" |
| start | Needs a new start | "Applies after a restart" stays in the row, with a Restart button. Restart is off while files are being copied or an edit is not saved, and names the reason |

- UI scale applies when the slider is released, because the knob would run away from the pointer. All other sliders apply while they move.
- The program writes 500 ms after the last change, on a worker thread, and before it ends. A failed write leaves the value in use and shows `Not saved: settings.toml is read only` with Try again.
- The window that has the page sends the change through the event loop, which replaces the shared `Arc<Settings>` and calls every consumer. No screen reads the file.
- Undo: Ctrl+Z on the page takes back the last change, up to 50, until the page closes. A reset of a section is one step.

### Settings file, reset, import, export

The `...` menu beside the search field has: Show changed settings, Open settings file, Open key file, Export, Import, Reset all.

- Open settings file writes the file first when there is none, then opens it in the system's editor for text. The file starts with `version = 1` and holds only what was changed, which keeps it readable. A comment at its top names the web page with all keys.
- An edit outside is noticed when a FastMedia window gets the focus: a worker compares the time of `settings.toml` and `keys.toml`. That needs no file watcher. A bad line shows a notice `settings.toml, line 7: viewer.fit has a value that does not fit` with Open. The other lines count. When the file cannot be read as TOML, the running values stay, a bar at the top of the page names the line, and the controls are off until it is fixed, since `Settings::save` refuses such a file.
- Reset of a setting removes its line from the file, so a later change of the default reaches the user. `Settings::save` writes changed values today and cannot remove one, `file::remove` exists.
- Reset section and Reset all act at once and show `Browser reset, 6 settings` with Undo for 8 s. Reset all leaves keys, servers, passwords, history, stars and thumbnails alone and says so in its dialog, which exists only for this one because Undo ends with the page.
- Export writes one file, `FastMedia settings.toml`, with the tables `[settings.*]` and `[keys.*]`. It leaves out servers, history, window sizes, folders of this computer and `privacy.private_folders`, and says so.
- Import first shows what would happen: "12 settings and 4 keys change", a box for each of the two, and the list. It keeps `settings.before-import.toml`. Program lines (`files.external`, `advanced.libmpv`, `advanced.mpv_options`) are shown apart with their boxes off, because a file from the internet could start a program through them.

### Portable mode

`Paths::resolve` turns it on when a writable folder `data` stands beside the program. Storage shows it as text with no switch:

- `Portable: settings and thumbnails are in D:\Tools\FastMedia\data`, with Open folder.
- Otherwise "Make a portable copy" asks for a folder, copies the program and makes `data` with settings and keys. It leaves passwords out and says: `Passwords stay in the key store of this computer. You will have to type them again.`
- In portable mode "Check for new versions", "Default program" and the recent list of the system are hidden, since they write outside the folder.
- `data` that cannot be written: one notice `The data folder can't be written. Settings go to your user folder.`

### Rows that are actions

These have no key and are not counted.

| Section | Row | Button |
| --- | --- | --- |
| General | Default program. Choose which files open in FastMedia. | Choose: the page of Windows, a list of types on Linux, Finder's advice on macOS |
| Servers | Saved servers. One row each with name, address, last used. | Edit, Remove, Add |
| Servers | Trusted servers. Fingerprints and certificates you accepted, with the date. | Forget |
| Files | Undo list. Not shown until file actions exist. | |
| Storage | Thumbnails: `412 MB of 1 GB` over a 2 px bar | Clear |
| Storage | Files from servers: `3.1 of 5 GB`, one row for each server | Clear, Clear all |
| Storage | Where things are: settings, database, thumbnails, log | Open for each |
| Privacy | Recent folders and files, places where you stopped | Clear, with the count |
| Performance | In use: graphics chip, interface, memory for pictures | Copy |
| Advanced | Report a problem: version, system, chip, changed settings | Copy |
| About | Version, licences, web page | Show |

Clear works without a question where the program can make the data again (thumbnails, server files that are not marked Keep offline). It asks for history, because that is gone. Sizes are counted on a worker, with "Counting" until then.

### Design of the code

- One table is the source for the file, the page, the search and the palette. `fm-config` holds, for each key: section and name, store (`settings`, `state` or `keys`), kind with its range or choices, default, when it applies, and whether it is ready. It knows no text and no controls beyond the kind.
- One file per section, `crates/fm-config/src/settings/<section>.rs`, each with a plain struct and its table. `Settings` stays a struct of structs, so `settings.viewer.fit` keeps working. The present `fields` list becomes the join of these tables. `Ranged` gets `u32`, `u64` and stops.
- `fm-config` stays without a dependency on the shell. The page asks for a value as `Value { Bool, Number, Choice(&'static str), Text, List }` by index in the table, and gives one back.
- Text ids follow the key: `set-viewer-fit`, `set-viewer-fit-about`, `set-viewer-fit-shrink`, `set-viewer-fit-words`, in `locales/en/settings.ftl`. A test fails when a key that is ready has no title, when a choice has no text, or when a key exists twice.
- "The usual view" of the browser lives in `state.toml`. It follows what the user last did in the grid, as `08-browser-gaps.md` wants, and the page shows and changes the same value. The rule for everything else: a command such as `Ctrl+Shift+B` changes the window only, a setting is the value that a new window begins with, and a change on the page reaches open windows too.
- `Contexts::EVERYWHERE` is the only active context while the page is open, so arrows and letters never turn the picture below.

## 4. Inventory

How to read the tables:

- File: `yes` is in `fm-config` today, `no` is new in `settings.toml`, `state` belongs in `state.toml`, `keys` in `keys.toml`.
- Code: `read` follows the setting today, `partly` has a gap named in the next column, `fixed` works with a value in the source that has to be replaced, `none` belongs to a feature that is not built, so the row stays hidden until it is.
- The words in code marks under Choices are the values in the file. Existing keys keep their names, even when the page shows them in another section.
- Paths: `shell`, `ui`, `engine` are the `src` folders of `crates/fm-shell`, `crates/fm-ui` and `crates/fm-engine`. `viewer/` and `browser/` are inside `shell`.

| Section | Settings | In the file today | Read | Fixed in the source | Feature missing |
| --- | --- | --- | --- | --- | --- |
| General | 8 | 1 | 1 | 4 | 3 |
| Appearance | 9 | 3 | 3 | 5 | 1 |
| Animation | 7 | 3 | 3 | 3 | 1 |
| Browser | 30 | 0 | 0 | 14 | 16 |
| Viewer | 22 | 2 | 2 | 12 | 8 |
| Pictures | 13 | 1 | 1 | 7 | 5 |
| Video and audio | 32 | 0 | 1 | 13 | 18 |
| 3D | 12 | 0 | 0 | 7 | 5 |
| Documents | 7 | 0 | 0 | 0 | 7 |
| Servers | 13 | 0 | 0 | 7 | 6 |
| Files | 9 | 0 | 0 | 0 | 9 |
| Storage | 4 | 0 | 0 | 2 | 2 |
| Privacy | 6 | 0 | 0 | 0 | 6 |
| Performance | 6 | 0 | 0 | 5 | 1 |
| Keyboard and mouse | 8 | 0 | 0 | 7 | 1 |
| Advanced | 9 | 0 | 0 | 7 | 2 |
| All | 195 | 10 | 11 | 93 | 91 |

A line without a key is the title of a group.

### General

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `browser.start` | Start with<br>What the program shows when you open it without a file. | Select, folder button | `start_view` | Start view `start_view`, Last folder `last_folder`, A folder: its path | no | fixed | `places/mod.rs` 172 opens Pictures, then Home; start view comes with M6.5 | start |
| `general.open_files_in` | Open files in<br>Where a file goes that you open from the file manager while FastMedia runs. | Select | `automatic` | A free window `automatic`, A new window `new_window`, The same window `same_window` | yes | read | `event_loop.rs` 615, `open.rs` | now |
| `general.single_instance` | Run as one program<br>Files you open later go to the running program. Turn off to start a second one each time. | Toggle | on |  | no | fixed | `fm-instance`, `args.rs` | start |
| `general.remember_windows` | Remember window size and position<br>New windows open where the last one was. | Toggle | on |  | no | fixed | Fixed size 1200 x 800 in `window.rs` 36, values belong in `state.toml` (bug 164) | start |
| `general.language` | Language<br>The language of menus and messages. | Select | `system` | Same as the system `system`, then one entry per folder in `locales` | no | none | `fm_ui::text::load` exists and nobody calls it | now |
| `general.dates` | Dates<br>How dates are written. | Select | `system` | Same as the system `system`, 2025-03-14 `iso` | no | fixed | ISO form in the info panel (bug 257) | now |
| `general.check_updates` | Check for new versions<br>Looks for a new version once a week. Nothing about you or your files is sent. | Toggle | off |  | no | none | Updater of 06, section 6 | now |
| `general.tips` | Tips<br>Shows a hint when you use a part of the program for the first time. | Toggle | on |  | no | none | First run notice, M6.5 | now |

### Appearance

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `appearance.theme` | Theme<br>Light or dark windows and menus. | Segments | `system` | System `system`, Dark `dark`, Light `light` | yes | read | `window.rs`, `theme` | now |
| `appearance.contrast` | High contrast<br>Black, white and thicker lines. | Select | `system` | Same as the system `system`, On `on`, Off `off` | no | none | `ThemeKind` has the theme, `theme()` in `window.rs` never picks it | now |
| `appearance.accent` | Accent colour<br>The colour of the chosen item, the focus ring and the played part of a timeline. | Swatches | `yellow` | Yellow, Blue, Green, Orange, Grey | no | fixed | `fm-ui/src/theme/colors.rs` | now |
| `appearance.ui_scale` | Size of text and buttons<br>On top of the scale of your display. | Slider, applied on release | 100% | 75% to 200%, steps of 5 | yes | read | `window.rs` 224 | now |
| `appearance.density` | Spacing<br>Touch makes rows and buttons larger. | Segments | `regular` | Regular `regular`, Touch `touch` | no | fixed | `Theme::with_density` exists | now |
| `appearance.canvas` | Background in a window<br>The colour behind pictures and videos. | Swatches | `theme` | Theme, Black, Dark, Mid grey, Light, White | yes | read | `viewer/mod.rs` 253 | now |
| `appearance.canvas_full_screen` | Background in full screen<br>The colour behind pictures and videos in full screen. | Swatches | `black` | Same as in a window `window`, then the colours above | no | fixed | `canvas_full` in `window.rs` | now |
| `viewer.strip` | Title strip<br>Shows the folder, the name and the window buttons above the picture. When off, it appears at the top edge. | Toggle | on |  | no | fixed | `ViewOptions::strip`, `Ctrl+Shift+H` | now |
| `viewer.strip_items` | In the title strip<br>What the strip says about the file. | Tick list | all | Folder, Position, Pixel size, Zoom | no | fixed | `viewer/strip.rs` | now |

### Animation

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `appearance.motion` | Animation<br>Movement when pictures open, close, zoom and fit. | Select | `system` | Same as the system `system`, On `on`, Reduced `reduced`, Off `off` | yes | partly | `window.rs` 219 reads it, `system` counts as on (bug 169) | now |
| `appearance.motion_speed` | Speed<br>How fast things move. | Slider | 1x | 0.5x to 2x, steps of 0.25 | yes | read | `MotionClock::speed` | now |
| `animation.open_close` | Grow from the thumbnail<br>A picture grows out of its place in the grid and returns there. | Select | `always` | Always `always`, Only with the mouse `mouse`, Never `never` | no | fixed | `transition/mod.rs`, `browser/morph.rs` | now |
| `animation.zoom` | Smooth zoom<br>Zoom steps and fit changes glide to their new size. | Toggle | on |  | no | fixed | `tokens::ZOOM_TAU`, `tokens::FIT`, `viewer/camera.rs` | now |
| `animation.panels` | Sliding panels<br>Edge panels slide in. When off, they appear at once. | Toggle | on |  | no | fixed | `tokens::PANEL_IN`, `fm-ui/src/edge.rs` | now |
| `animation.scroll` | Smooth scrolling<br>The grid glides when you turn the wheel. | Toggle | on |  | no | none | The grid scrolls directly today, UI spec 12 | now |
| `viewer.drag_to_close` | Drag down to close<br>Pull a picture that fits the window down to return to the grid. | Toggle | off |  | yes | read | `transition/drag.rs`, untested on 3D (bug 235) | now |

### Browser

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| | The usual view | | | | | | | |
| `browser.view` | View<br>How a folder looks. | Segments | `grid` | Grid `grid`, List `list` | state | none | List view, 08 row 31 | now |
| `browser.size` | Thumbnail size<br>The size of the pictures in the grid. | Slider with six stops | 160 | 96, 128, 160, 208, 256, 320 | state | fixed | `EDGE` in `browser/mod.rs` 41, `EDGES` in `ui/grid/mod.rs`, not saved (bug 191) | now |
| `browser.cell` | Shape<br>Whole pictures, or squares with the edges cut off. | Segments | `whole` | Whole `whole`, Square `square` | no | fixed | `ui/grid/layout.rs`, 08 row 55 | now |
| `browser.sort` | Sort by<br>The order of files. | Select | `name` | Name `name`, Date changed `modified`, Date taken `taken`, Size `size`, Type `kind`, Dimensions `dimensions`, Length `length` | state | fixed | `Sort::default`, not saved (bug 191). Taken, dimensions and length need 08 row 34 | now |
| `browser.descending` | Reverse order<br>Largest, newest or last first. | Toggle | off |  | state | fixed | `Sort::default` | now |
| `browser.group` | Group by<br>Splits a folder under headings. | Select | `none` | Nothing `none`, Day `day`, Month `month`, Type `kind`, First letter `letter`, Size `size` | state | none | 08 row 41 | now |
| `browser.folders_first` | Folders first<br>Folders stand above files in every order. | Toggle | on |  | state | fixed | `Sort::folders_first` | now |
| `browser.hidden` | Hidden files<br>Shows files and folders that the system hides. | Toggle | off |  | state | fixed | `FolderView::hidden`, `Ctrl+H` | now |
| `browser.remember_folders` | Remember the view of each folder<br>A folder keeps the size and order you chose in it. Others use the choices above. | Toggle | on |  | no | none | 08 row 40 | now |
| | Thumbnails | | | | | | | |
| `browser.thumbs_pictures` | Pictures<br>Shows pictures as thumbnails. When off, they have an icon. | Toggle | on |  | no | fixed | `engine/thumbs/mod.rs` | now |
| `browser.thumbs_video` | Videos<br>Shows a frame of each video. | Toggle | on |  | no | fixed | `shell/media_thumbs.rs` takes `Video` | now |
| `browser.thumbs_audio` | Music<br>Shows the cover stored in a song or beside it. | Toggle | on |  | no | none | `Maker::takes` refuses audio | now |
| `browser.thumbs_models` | 3D models<br>Shows a small view of each model. | Toggle | on |  | no | none | M5.6 (bug 237) | now |
| `browser.thumbs_documents` | Documents<br>Shows the first page. | Toggle | on |  | no | none | Document feature | now |
| `browser.thumbs_folders` | Folders<br>What a folder shows of its contents. | Select | `composed` | Icon only `off`, Its cover picture `cover`, Up to four pictures `composed` | no | none | Folder pictures, asked for by the owner | now |
| `browser.video_frame_at` | Frame of a video<br>How far into a video its thumbnail is taken. | Slider | 10% | 0% to 50%, steps of 5 | no | fixed | `PLACE` in `fm-video/src/extract.rs` 30 | new thumbnails |
| `browser.exact_thumbs` | Always make thumbnails from the full picture<br>Slower. Turn on when cameras store a wrong small picture in the file. | Toggle | off |  | no | fixed | Decoders take the small picture inside the file when it is large enough | new thumbnails |
| | Cells | | | | | | | |
| `browser.names` | Names<br>Shows the name under each thumbnail. | Toggle | on |  | no | fixed | `ui/grid/layout.rs` | now |
| `browser.extensions` | File extensions<br>Shows endings such as .jpg in names. | Toggle | on |  | no | fixed | `ui/text/name.rs` | now |
| `browser.details` | Second line<br>What stands under the name. | Select | `auto` | Follows the order `auto`, Date `date`, Size `size`, Dimensions `dimensions`, Nothing `none` | no | fixed | From cells of 208 on, `TWO_LINES` in `ui/grid/layout.rs` | now |
| `browser.badges` | Length and type<br>Shows the length of videos and songs, and types such as RAW or GLB. | Toggle | on |  | no | none | 08 row 15 | now |
| `browser.ratings` | Stars and marks<br>Shows your stars and marks on the thumbnails. | Toggle | on |  | no | none | 08 row 32 | now |
| `browser.folder_counts` | Number of items in folders<br>Shows a count under each folder name. | Toggle | on |  | no | none | 08 row 47 | now |
| `browser.hover_card` | Details on hover<br>Shows the full name, size and date when the pointer rests on a file. | Toggle | on |  | no | none | 08 row 17 | now |
| `browser.hover_scrub` | Play through videos on hover<br>Moving the pointer across a video shows its frames. | Select | `local` | On this computer `local`, Always `always`, Off `off` | no | none | 08 row 39 | now |
| | Behaviour | | | | | | | |
| `browser.open_with` | Open files with<br>How many clicks open a file or folder. | Segments | `double` | Double click `double`, Single click `single` | no | fixed | `browse.open` on `DoubleClick` | now |
| `browser.thumbs_ahead` | Prepare thumbnails ahead<br>Makes them while you do nothing, so a folder is ready when you open it. | Choice | `near` | Only the open folder `off`, The folders around it too `near`, My places too `places` | no | none | 14 section 7 | now |
| `browser.thumbs_ahead_folders` | Folders to prepare<br>With those inside them. Also addresses of folders on servers. | List of folders | empty | Up to 100 | no | none | 14 section 7 | now |
| `browser.watch` | Watch the folder<br>New and deleted files appear by themselves. | Toggle | on |  | no | none | 08 row 5 | now |
| `browser.tree_follows` | Tree follows the folder<br>The folder on screen is opened in the sidebar. | Toggle | on |  | no | none | 08 row 19 | now |
| `browser.other_files` | Files FastMedia can't show<br>What a double click does with them. | Select | `system` | Open in their own program `system`, Nothing `ignore` | no | none | 08 row 10 | now |
| `browser.raw_jpeg` | RAW and JPEG of one photo<br>How a pair with the same name appears. | Select | `together` | As one item `together`, As two items `apart`, Only the JPEG `hide_raw` | no | none | 08 row 35 | now |

### Viewer

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `viewer.fit` | Size of a picture when it opens<br>Used until you choose another size. | Select | `shrink` | 100% `actual`, Fit large pictures only `shrink`, Fit all `all`, Fill the window `fill`, Fit width `width`, Fit height `height` | yes | read | `viewer/camera.rs` | now |
| `viewer.keep_zoom` | Keep zoom and position<br>The next picture keeps the zoom and place of the last one. | Toggle | off |  | no | fixed | `view.zoom_lock`, per window | now |
| `viewer.zoom_at` | Zoom towards<br>The point that stays in place when you zoom with the wheel. | Segments | `pointer` | Pointer `pointer`, Middle `middle` | no | fixed | `viewer/camera.rs` | now |
| `viewer.zoom_step` | Zoom step<br>How much one step of the wheel or key changes the size. | Slider | 25% | 5% to 100%, steps of 5 | no | fixed | `NOTCH` in `viewer/camera.rs` 9 | now |
| `viewer.click` | A click on a picture<br>What one click does. With 100%, a double click no longer opens full screen. | Select | `nothing` | Nothing `nothing`, Switch between 100% and fit `actual` | no | fixed | `Hold` and `Click` in `viewer/image.rs` | now |
| `viewer.hold_to_zoom` | Hold to look closely<br>Pressing and holding the left button shows the picture at 100%. | Toggle | on |  | no | fixed | `viewer/image.rs` | now |
| `viewer.wrap_at_end` | Go round at the end of a folder<br>A second press at the last file goes to the first. | Toggle | on |  | yes | read | `viewer/moves.rs` | now |
| `viewer.next_folder` | Go on in the next folder<br>A second press at the last file opens the next folder. This comes before going round. | Toggle | off |  | no | none | `nav.next_folder` (bug 165) | now |
| `viewer.wheel_always_moves` | Wheel changes the file everywhere<br>Also over videos and 3D models, where the wheel changes volume or distance otherwise. | Toggle | off |  | no | fixed | `WHEEL_CARRIES` in `viewer/video.rs` and `model.rs` | now |
| `viewer.preload` | Pictures ready in advance<br>More makes a fast run smoother and uses more memory. | Select | `automatic` | Off `off`, Few `few`, Automatic `automatic`, Many `many` | no | fixed | `reach` in `engine/policy.rs`: 3 ahead and 2 behind | now |
| `viewer.status` | Text in full screen<br>Shown at the lower left. | Select | `off` | Nothing `off`, Name and position `name`, All details `full` | no | fixed | `Status` in `viewer/mod.rs`, forgotten at the end (bug 164) | now |
| `viewer.name_on_change` | Show the name after each change<br>In full screen, for a moment. | Toggle | on |  | no | fixed | `NAME_FOR`, 1.5 s, `viewer/mod.rs` 61 | now |
| `viewer.edge_panels` | Panels at the edges<br>Moving the pointer to an edge shows the filmstrip, tools and details. Keys and menus work without this. | Toggle | on |  | no | fixed | `ui/edge.rs` (bug 253) | now |
| `viewer.edge_delay` | Delay at the edges<br>How long the pointer has to stay at an edge. | Slider | 80 ms | 0 to 500 ms, steps of 20 | no | fixed | `DWELL` in `ui/edge.rs` 24 | now |
| `viewer.remember_pins` | Keep pinned panels<br>Panels that you pin are there again in the next window. | Toggle | on |  | no | none | Pins go to `state.toml` (bug 255) | now |
| `viewer.hide_pointer` | Hide the pointer after<br>In full screen, and over a playing video. | Slider | 2 s | 1 to 10 s, Never | no | fixed | `CALM_AFTER` in `viewer/mod.rs` 59, shared with the strip and the controls | now |
| `viewer.full_screen` | Open files in full screen<br>Applies to files you open from the grid and from the system. | Toggle | off |  | no | none | `open_item`, `open.rs` | now |
| `viewer.resize_window` | Fit the window to the picture<br>The window changes its size with each picture. | Toggle | off |  | no | none | UI spec 3, window rules | now |
| | Slideshow | | | | | | | |
| `slideshow.seconds` | Time per picture<br>Videos play to their end. | Number | 5 s | 1 to 120 s | no | none | `view.slideshow` | now |
| `slideshow.order` | Order | Segments | `folder` | As in the folder `folder`, Random `random` | no | none | `view.slideshow` | now |
| `slideshow.repeat` | Start again at the end | Toggle | on |  | no | none | `view.slideshow` | now |
| `slideshow.fade` | Fade between pictures | Select | `0` | None `0`, 200 ms, 400 ms, 800 ms | no | none | `view.slideshow` | now |

### Pictures

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `image.smoothing` | Enlarged pictures<br>How a picture looks above 100%. | Select | `auto` | Smooth, square pixels from 400% `auto`, Always smooth `smooth`, Always square pixels `sharp` | no | fixed | `CanvasOptions::enlarge` | now |
| `image.pixel_grid` | Pixel grid<br>Draws lines between pixels from 800%. | Toggle | on |  | yes | read | `viewer/mod.rs` 262 | now |
| `image.pixel_values` | Pixel values<br>Writes the colour in each pixel from 4800%. | Toggle | on |  | no | fixed | `HEX_FROM` in `viewer/mod.rs` 65 | now |
| `image.transparency` | Behind transparent parts | Select | `checkerboard` | Checkerboard `checkerboard`, Black `black`, White `white`, Background colour `canvas` | no | fixed | `Behind` in `viewer/mod.rs`, forgotten at the end | now |
| `image.use_profiles` | Use the colours a file asks for<br>Applies the colour profile inside a picture. Turn off to see the plain values. | Toggle | on |  | no | fixed | `fm-decode/src/profile.rs` | next file |
| `image.display_profile` | Colours of the display<br>Where the profile of your display comes from. | Select, file button | `system` | From the system `system`, sRGB `srgb`, A file: its path | no | none | Task C2 (bug 129) | now |
| `image.hdr` | HDR<br>Uses the full brightness of an HDR display. | Toggle | on |  | no | none | `SurfaceOptions::hdr` is always false in `shell/present.rs` 43 | start |
| `image.raw` | RAW photos<br>The preview is what the camera made. Developing is slower and has every pixel. | Segments | `preview` | Preview `preview`, Develop `develop` | no | fixed | `fm-decode/src/raw.rs` reads the preview only | next file |
| `image.animate` | Play animated pictures<br>When off, they start on the first frame. | Toggle | on |  | no | fixed | `fm-canvas/src/anim.rs` | next file |
| `image.animation_loops` | Repeat animated pictures | Segments | `file` | As the file says `file`, Always `always` | no | fixed | `fm-decode/src/anim` | next file |
| `image.jpeg_quality` | JPEG quality when saving | Slider | 92 | 60 to 100 | no | none | Editing, M6.6 | now |
| `image.backup` | Keep the original when saving<br>A copy with .bak at the end stays beside the file. | Toggle | on |  | no | none | Editing, M6.6 | now |
| `image.keep_dates` | Keep the date when saving | Toggle | off |  | no | none | Editing, M6.6 | now |

### Video and audio

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| | Picture | | | | | | | |
| `playback.hardware` | Use the graphics chip<br>Takes load off the processor. Turn off when a video shows blocks or stops. | Toggle | on |  | no | fixed | `hwdec` `auto-copy` in `fm-video/src/player.rs` 44 | next file |
| `playback.films_on_gpu` | Keep videos on the graphics chip<br>Plays 4K at full size with little work for the processor. Windows only for now. Turn off when a video looks wrong. | Toggle | on |  | no | fixed | `fm-video/src/player/frames.rs` | next file |
| `playback.hdr_on_gpu` | Also for HDR videos<br>Fits their brightness to the screen. Without this they look pale. | Toggle | on |  | no | fixed | `fm-video/src/player/frames.rs`, only with `playback.films_on_gpu` | next file |
| `playback.largest_picture` | Largest video picture<br>Larger videos are reduced to this. Higher values need a fast processor. | Select | `1080p` | 1080p `1080p`, 1440p `1440p`, 4K `2160p`, Size of the window `window` | no | fixed | `MOST_PIXELS` in `fm-video/src/port.rs` 18. Hidden once frames stay on the GPU | now |
| `playback.deinterlace` | Remove lines in old recordings<br>For television and camcorder files. | Segments | `auto` | Automatic `auto`, Off `off` | no | none | mpv `deinterlace` | now |
| | Starting and ending | | | | | | | |
| `playback.autoplay` | Play at once<br>Turn off to open videos paused. | Toggle | on |  | no | fixed | `Player::load_at` | next file |
| `playback.resume` | Continue where you stopped<br>For videos watched for more than a minute. | Segments | `always` | Always `always`, Ask `ask`, Never `never` | no | partly | `viewer/video.rs` 45 and 164, only until the window closes (bug 201) | next file |
| `playback.next` | Play the next file<br>Goes on at the end of a video. | Toggle | off |  | no | fixed | `keep-open` in `player.rs` | now |
| `playback.background` | Keep playing music while browsing | Toggle | on |  | no | none | 08 row 49 (bug 250) | now |
| `audio.open_in` | Songs open in<br>A bar under the grid, or the whole window. | Segments | `bar` | Bar `bar`, Window `viewer` | no | none | 08 row 49 | now |
| `playback.awake` | Keep the screen on<br>While a video plays. | Toggle | on |  | no | none | No call exists in `fm-platform` | now |
| | Sound | | | | | | | |
| `playback.remember_volume` | Remember the volume | Toggle | on |  | no | none | Value in `state.toml` (bug 201) | now |
| `playback.start_volume` | Volume at the start<br>Used when the volume is not remembered. | Slider | 100% | 0% to 100% | no | fixed | mpv default | start |
| `playback.largest_volume` | Largest volume<br>Above 100% quiet files get louder and loud ones can distort. | Select | `100` | 100%, 130%, 150%, 200% | no | fixed | Slider range in `viewer/video.rs` | now |
| `playback.loudness` | Even out loudness<br>Uses the ReplayGain values in music files. | Select | `off` | Off `off`, Per song `track`, Per album `album` | no | none | mpv `replaygain` | now |
| `playback.device` | Sound output | Select | `auto` | Same as the system `auto`, then the devices found | no | none | mpv `audio-device` (bug 244) | now |
| `playback.exclusive` | Use the sound device alone<br>Other programs are silent while FastMedia plays. | Toggle | off |  | no | none | mpv `audio-exclusive` | next file |
| | Keys and controls | | | | | | | |
| `playback.short_step` | Short step<br>For the Left and Right keys and the wheel over the timeline. | Number | 5 s | 1 to 60 s | no | fixed | `default_keys.toml`, `notch` in `viewer/video.rs` | now |
| `playback.long_step` | Long step<br>For the Up and Down keys. | Number | 60 s | 5 to 600 s | no | fixed | `default_keys.toml` | now |
| `playback.volume_step` | Volume step<br>For one step of the wheel or a key. | Number | 2% | 1% to 20% | no | fixed | `default_keys.toml`, `notch` in `viewer/video.rs` | now |
| `playback.remember_speed` | Keep the speed for the next file | Toggle | off |  | no | fixed | `reset-on-next-file` in `player.rs` | next file |
| `playback.hide_controls` | Hide the controls after<br>When the pointer rests over a video. | Slider | 2 s | 1 to 10 s | no | fixed | `HIDE_AFTER` in `viewer/controls.rs` 24 | now |
| `playback.timeline_preview` | Small picture over the timeline<br>Shows the place under the pointer. | Toggle | on |  | no | none | M3.10 (bug 243) | now |
| | Languages and subtitles | | | | | | | |
| `playback.audio_languages` | Language of the sound<br>The first one that a file has is chosen. | Ordered list | empty | Language names, stored as codes. Empty follows the file | no | none | mpv `alang` | next file |
| `playback.subtitle_languages` | Language of subtitles<br>The first one that a file has is chosen. | Ordered list | empty | As above. Empty uses the language of the program | no | none | mpv `slang` | next file |
| `playback.subtitles` | Subtitles at the start | Select | `auto` | As the file says `auto`, On when there are any `on`, Off `off`, As last time `last` | no | fixed | mpv default | next file |
| `playback.subtitle_files` | Subtitle files beside a video | Select | `same_name` | With the same name `same_name`, With a similar name `similar`, Off `off` | no | fixed | mpv `sub-auto` | next file |
| `playback.subtitle_size` | Size of subtitles | Slider with sample line | 100% | 50% to 200%, steps of 5 | no | none | mpv `sub-scale` | now |
| `playback.subtitle_colour` | Colour of subtitles | Swatches | `white` | White, Yellow, Light grey | no | none | mpv `sub-color` | now |
| `playback.subtitle_edge` | Edge of subtitles<br>Makes text readable on any picture. | Select | `outline` | Outline `outline`, Shadow `shadow`, Dark box `box` | no | none | mpv `sub-border-style` | now |
| `playback.subtitle_position` | Height of subtitles<br>100% is at the lower edge. | Slider | 100% | 0% to 100% | no | none | mpv `sub-pos` | now |
| `playback.subtitle_style` | Subtitles with their own look<br>Some files bring fonts and colours. | Segments | `file` | Keep their look `file`, Use the look above `mine` | no | none | mpv `sub-ass-override` | now |
| | Saved frames | | | | | | | |
| `playback.frames_folder` | Save frames to | Folder | `Pictures/FastMedia` | A folder, or Beside the video | no | none | `playback.save_frame` (bug 203) | now |
| `playback.frames_format` | File type of saved frames | Segments | `png` | PNG `png`, JPEG `jpeg` | no | none | `playback.save_frame` | now |

### 3D

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `model.light` | Light | Select | `studio` | Studio `studio`, Daylight `daylight`, Overcast `overcast`, From the side `side` | no | fixed | `Lighting::default` in `fm-3d/src/light.rs` | next file |
| `model.shading` | Surface | Select | `material` | Material `material`, Clay `clay`, Directions `normals`, Test pattern `checker` | no | fixed | `Shading::default` in `fm-3d/src/surface.rs` | next file |
| `model.grid` | Ground grid<br>Shows the ground with squares. | Toggle | off |  | no | fixed | `Look::grid` | next file |
| `model.projection` | View<br>Perspective looks natural. Parallel keeps equal lengths equal. | Segments | `perspective` | Perspective `perspective`, Parallel `parallel` | no | none | `model.perspective` (bug 230) | next file |
| `model.up_stl` | Up in STL files<br>The file does not say which way is up. | Segments | `z` | Z `z`, Y `y` | no | fixed | `fm-model/src/stl.rs` 34 | next file |
| `model.up_other` | Up in OBJ and PLY files<br>The file does not say which way is up. | Segments | `y` | Y `y`, Z `z` | no | fixed | `fm-model` | next file |
| `model.units` | Units<br>For sizes in the details and on the grid. | Select | `file` | As the file says `file`, mm, cm, m, in | no | none | Grid label (bug 231) | now |
| `model.animate` | Play animations at once | Toggle | on |  | no | none | M5.4 (bug 233) | next file |
| `model.turntable` | Turn slowly until touched | Toggle | off |  | no | none | `fm-model/src/camera.rs` | next file |
| `model.drag` | Dragging turns<br>The model follows your hand, or the camera does. | Segments | `model` | The model `model`, The camera `camera` | no | fixed | `fm-model/src/camera.rs` | now |
| `model.wheel_step` | Distance per wheel step | Slider | 10% | 2% to 30% | no | fixed | `NOTCH` in `fm-model/src/camera.rs` | now |
| `model.background` | Background | Segments | `canvas` | Same as pictures `canvas`, The surroundings `environment` | no | none | Environment maps (bug 232) | now |

### Documents

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `document.fit` | Page size when it opens | Segments | `width` | Fit width `width`, Whole page `page` | no | none | PDF and comics, 05 | now |
| `document.layout` | Pages | Segments | `single` | One `single`, Two `double`, Scroll `scroll` | no | none | PDF and comics | now |
| `document.direction` | Pages turn<br>A comic that says it is manga opens right to left. | Segments | `ltr` | Left to right `ltr`, Right to left `rtl` | no | none | Comics | now |
| `document.cover_alone` | Cover on its own<br>When two pages are shown. | Toggle | on |  | no | none | Comics | now |
| `document.crop` | Cut off empty margins | Toggle | off |  | no | none | PDF and comics | now |
| `document.remember_page` | Open at the last page | Toggle | on |  | no | none | 08 row 48 | next file |
| `document.archives` | Open comic files as books<br>CBZ and similar files. When off, they open as folders. | Toggle | on |  | no | none | Comics | next file |

### Servers

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `remote.keep_files` | Keep opened files on this computer<br>They open faster next time and work without the server. | Toggle | on |  | no | fixed | `Originals` in `fm-vfs/src/remote/originals.rs` | now |
| `remote.cache_mb` | Space for files from servers<br>The files unused for the longest time go first. | Slider with stops | 5 GB | 500 MB to 200 GB, No limit | no | fixed | `Originals::USUAL_LIMIT` | now |
| `remote.thumbs` | Thumbnails from servers<br>Making them here fetches the whole file when the server has no small copies. | Select | `small` | Always `always`, Small files and server copies `small`, Only server copies `server`, Off `off` | no | fixed | `SMALL` in `fm-vfs/src/remote.rs`, originals of any size over SFTP (bug 221) | now |
| `remote.thumb_mb` | Largest file fetched for a thumbnail | Slider | 8 MB | 1 to 100 MB | no | none | The 8 MB rule of the UI spec is not built | now |
| `remote.folder_thumbs` | Pictures on server folders<br>Looks into every folder on screen. | Toggle | off |  | no | none | Folder pictures | now |
| `remote.timeline_preview` | Timeline pictures for server videos<br>Each one costs a request. | Toggle | off |  | no | none | M3.10 | now |
| `remote.preload` | Pictures fetched in advance | Select | `automatic` | Off `off`, One `one`, Automatic `automatic`, Five `five` | no | fixed | `reach` in `engine/policy.rs`: 2 ahead and 1 behind | now |
| `remote.offline_lists` | Remember folder contents<br>Shows a folder at once, and when the server is away. | Toggle | on |  | no | none | Bug 278 | now |
| `remote.reconnect` | Connect again by itself | Toggle | on |  | no | none | Bug 277 | now |
| `remote.connect_seconds` | Give up connecting after | Number | 10 s | 3 to 60 s | no | fixed | `CONNECT` in `copyparty.rs` and `sftp.rs` | new connection |
| `remote.answer_seconds` | Give up waiting for an answer after | Number | 20 s | 5 to 120 s | no | fixed | `SILENCE`, `THUMB` and `ANSWER` in `fm-net` | new connection |
| `remote.transfers` | Copies at the same time | Number | 2 | 1 to 8 | no | none | 08 row 8 | now |
| `remote.known_hosts` | Trust servers that SSH knows<br>Uses the known_hosts file of your account. | Toggle | on |  | no | fixed | `fm-net/src/sftp.rs` 121 | new connection |

### Files

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `files.confirm_trash` | Ask before moving files to the trash<br>Undo is offered either way. | Toggle | off |  | no | none | 08 row 1 | now |
| `files.after_delete` | After deleting in the viewer | Select | `next` | Show the next file `next`, Show the previous file `previous`, Return to the grid `grid` | no | none | 08 row 1 | now |
| `files.same_name` | When a name exists | Select | `ask` | Ask `ask`, Keep both `keep_both`, Replace if newer `newer`, Skip `skip` | no | none | 08 row 8 | now |
| `files.drop` | Dropping files on a folder | Select | `system` | Move on one drive, copy to another `system`, Copy `copy`, Move `move`, Ask `ask` | no | none | 08 row 38 | now |
| `files.move_sidecars` | Take subtitles and notes along<br>Files such as .srt and .xmp move with their video or photo. | Toggle | on |  | no | none | 08 row 36 | now |
| `files.quote_paths` | Copy paths with quotation marks | Toggle | off |  | no | none | 08 row 25 | now |
| `files.targets` | Folders for copying and moving<br>Reached with the digits 1 to 9. | Ordered list | empty | Up to nine folders | no | none | 08 row 37 | now |
| `files.external` | Other programs<br>Programs in the Open with menu. The first one is on Shift+Enter. | Ordered list | empty | Name, program, arguments | no | none | `files.open_external` | now |
| `files.write_ratings` | Save stars beside the photo<br>Writes an .xmp file that other programs can read. | Toggle | off |  | no | none | 05, section 2 | now |

### Storage

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `storage.thumbnails_mb` | Space for thumbnails<br>They are made again when needed. The usual value never takes more than 5% of the free space. | Slider with stops | 4 GB | 100 MB to 50 GB, No limit | no | fixed | `FileThumbs::USUAL_LIMIT`, set in `engine.rs` 126 | now |
| `storage.thumbnails_days` | Remove thumbnails not used for | Select | `0` | Never `0`, 30 days, 90 days, 1 year | no | none | 08 batch V | now |
| `storage.folder` | Folder for thumbnails and server files<br>Needs a drive that is always there. | Folder | empty | A folder. Empty uses the usual one | no | fixed | `Paths::cache` | start |
| `storage.logs_days` | Keep the log for | Select | `7` | 1 day, 7 days, 30 days, No log `0` | no | none | No log file is written yet (bug 41) | start |

### Privacy

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `general.history` | Remember recent folders and files<br>Used for the start view, Go to, and places where you stopped. | Toggle | on |  | no | none | 08 rows 44 and 48, M6.5 | now |
| `privacy.history_days` | Forget them after | Select | `0` | Never `0`, 1 day, 30 days, 90 days | no | none | M6.5 | now |
| `privacy.clear_at_end` | Forget them when FastMedia closes | Toggle | off |  | no | none | M6.5 | now |
| `privacy.private_folders` | Private folders<br>Nothing in them is remembered, and no thumbnails or server files are kept. | List | empty | Folders and places | no | none | Asked by every writer of history, thumbnails and originals | now |
| `privacy.system_recent` | Add opened files to the recent list of the system | Toggle | off |  | no | none | `fm-platform` | now |
| `privacy.log_names` | Write file names to the log<br>Turn on when you look for the cause of a problem. | Toggle | off |  | no | none | Log set-up of 06, 10.3 | now |

### Performance

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `performance.gpu` | Graphics chip<br>For computers with two. | Select | `automatic` | Automatic `automatic`, Saves power `low_power`, Fastest `fastest` | no | fixed | `GpuPreference` in `fm-gpu/src/context.rs`, never set | start |
| `performance.memory_mb` | Memory for pictures<br>More keeps more pictures ready. | Slider with stops | Automatic | Automatic `0`, 128 MB to 4 GB | no | fixed | `EngineConfig::cache_bytes`, `budget_for`: a sixteenth, 128 MB to 1 GB | now |
| `performance.gpu_memory_mb` | Graphics memory for pictures | Slider with stops | Automatic | Automatic `0`, 128 MB to 2 GB | no | fixed | `fm-gpu/src/pool.rs`: at most 512 MB | now |
| `performance.threads` | Pictures decoded at the same time | Slider | Automatic | Automatic `0`, 1 to 16 | no | fixed | `general_threads` in `engine.rs` 242: 2 to 6 | start |
| `performance.video_thumbs` | Video thumbnails made at the same time | Slider | 2 | 1 to 4 | no | fixed | `MEDIA_JOBS` in `engine/thumbs/mod.rs` 26 | now |
| `performance.thumbs_ahead_power` | Prepare thumbnails on<br>On a battery nothing is prepared while "Do less on battery" is on. | Choice | `mains` | Mains power only `mains`, Battery above 50% too `battery` | no | none | 14 section 7 | now |
| `performance.battery` | Do less on battery<br>Makes no thumbnails ahead of time and prepares one picture. | Toggle | on |  | no | none | No call exists in `fm-platform` | now |

### Keyboard and mouse

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `preset` | Keys like<br>Your own changes stay on top. | Select | `fastmedia` | FastMedia, FastStone, IrfanView, mpv | keys | none | `Keys::preset` is parsed, `Keymap::with_user` ignores it | now |
| `input.hold_ms` | Press and hold after | Slider | 180 ms | 100 to 600 ms | no | fixed | `HOLD` in `input/gesture.rs` 14 | now |
| `input.double_click_ms` | Time for a double click | Slider | System | System `0`, 200 to 900 ms | no | fixed | `DOUBLE_CLICK`: 500 ms in `gesture.rs`, 400 ms in `fm-platform/src/linux/pointer.rs` | now |
| `input.reverse_wheel` | Reverse the wheel for next and previous | Toggle | off |  | no | fixed | `default_keys.toml` | now |
| `input.reverse_zoom` | Reverse the wheel for zooming | Toggle | off |  | no | fixed | `default_keys.toml` | now |
| `input.swipe` | Swipe to the next picture<br>Two fingers to the side on a trackpad. | Toggle | on |  | no | fixed | `SWIPE` in `viewer/image.rs` 22 | now |
| `input.pan_speed` | Speed of moving with the arrow keys | Slider | 1200 px/s | 300 to 4000 px/s | no | fixed | `PAN_SPEED` in `viewer/mod.rs` 63 | now |
| `input.type_to_find` | Type to find a file<br>Letters jump to names in the grid. When off, letters can be keys for commands there. | Toggle | on |  | no | fixed | `TYPED_FOR` in `ui/grid/mod.rs` | now |

### Advanced

| Key | Shown to the user | Control | Default | Choices or range | File | Code | Used by, or where the value is now | Applies |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| `advanced.gpu_backend` | Graphics interface<br>Change this only when the picture stays black. | Select | `automatic` | Automatic, then what the system offers: Direct3D 12, Vulkan, Metal, OpenGL | no | fixed | `fm-gpu/src/context.rs`, last one in `state.toml` | start |
| `advanced.decode_seconds` | Give up on a picture after | Number | 10 s | 5 to 300 s | no | fixed | `DECODE_LIMIT` in `engine/core/picture.rs` 25 | next file |
| `advanced.full_megapixels` | Largest picture prepared in full<br>Larger ones wait until you zoom. | Number | 100 MP | 20 to 500 MP | no | fixed | `REST_PIXELS` in `engine/policy.rs` 17 | now |
| `advanced.preload_mb` | Largest file read in advance | Number | 200 MB | 10 to 2000 MB | no | fixed | `PREFETCH_INPUT` in `engine/policy.rs` 19 | now |
| `advanced.model_mb` | Largest 3D file | Number | 1024 MB | 100 to 8192 MB | no | fixed | `MAX_FILE` in `fm-model/src/lib.rs` 30 | next file |
| `advanced.resume_seconds` | Watched time before a video is remembered | Number | 60 s | 5 to 600 s | no | fixed | `WORTH_RESUMING` in `viewer/video.rs` 45 | now |
| `advanced.libmpv` | Player library<br>The file of libmpv. Empty looks in the usual places. | File | empty | A file | no | fixed | `FASTMEDIA_LIBMPV` in `fm-mpv-sys/src/library.rs` | start |
| `advanced.mpv_options` | Options for mpv<br>One per line, such as deband=yes. A wrong line is named and left out. | List | empty | `name=value` | no | none | `Options::mpv` in `player.rs` exists | next file |
| `advanced.log_level` | Log | Select | `info` | Problems `warn`, Normal `info`, Everything `debug` | no | none | Log set-up of 06, 10.3 | now |

Accent pairs, dark theme and light theme, then the fill. Contrast is the lowest over all six surfaces of a theme, computed with the formula of `fm_ui::theme::contrast`. All are above 4.5:1, and `#1A1A1A` on each fill is above 8:1.

| Accent | Dark | Light | Fill | Lowest in dark | Lowest in light |
| --- | --- | --- | --- | --- | --- |
| Yellow | `#F0B429` | `#6E4A00` | `#F0B429` | 5.6 | 5.2 |
| Blue | `#7DB7F0` | `#0F4C81` | `#7DB7F0` | 4.9 | 5.7 |
| Green | `#7CCB98` | `#1B5E35` | `#7CCB98` | 5.4 | 5.0 |
| Orange | `#F59E62` | `#8A3B00` | `#F59E62` | 4.9 | 5.0 |
| Grey | `#EDEDED` | `#1A1A1A` | `#B8B8B8` | 8.9 | 11.3 |

Yellow stays the default and the mark of the program. Grey is for people who judge colours. Green equals the `ok` colour, and a finished transfer has its tick as well.

### Values that should leave the source

The first wiring batch should take these, because users notice them and the value already exists:

| Value now | Where | Setting |
| --- | --- | --- |
| Cell 160 px, order by name, hidden files off, all lost | `browser/mod.rs` 41, `Sort::default` | `browser.size`, `browser.sort`, `browser.hidden` |
| Largest video frame 1920 x 1080 | `fm-video/src/port.rs` 18 | `playback.largest_picture` |
| Hardware decoding `auto-copy` | `fm-video/src/player.rs` 44 | `playback.hardware` |
| Pointer, strip and controls hide after 2 s, one constant | `viewer/mod.rs` 59, `viewer/controls.rs` 24 | `viewer.hide_pointer`, `playback.hide_controls` |
| Seek 5 s and 60 s, volume 2% | `default_keys.toml`, `viewer/video.rs` | `playback.short_step`, `playback.long_step`, `playback.volume_step` |
| Thumbnail store 4 GB, server files 5 GB | `fm-cache/src/thumbs.rs` 73, `fm-vfs/src/remote/originals.rs` 27 | `storage.thumbnails_mb`, `remote.cache_mb` |
| 3 pictures ahead, 2 behind | `engine/policy.rs` | `viewer.preload` |
| A sixteenth of the memory, 512 MB of graphics memory | `fm-cache/src/memory.rs` 151, `fm-gpu/src/pool.rs` | `performance.memory_mb`, `performance.gpu_memory_mb` |
| Connect 10 s, answer 20 s | `fm-net/src/copyparty.rs`, `sftp.rs` | `remote.connect_seconds`, `remote.answer_seconds` |
| Zoom step 1.25, hold 180 ms, edge delay 80 ms | `viewer/camera.rs`, `input/gesture.rs`, `ui/edge.rs` | `viewer.zoom_step`, `input.hold_ms`, `viewer.edge_delay` |
| Video thumbnail at 10% of the length | `fm-video/src/extract.rs` 30 | `browser.video_frame_at` |
| Browser starts in Pictures | `shell/places/mod.rs` 172 | `browser.start` |

`playback.short_step` and its two neighbours need a word in the key file: `"Right" = "playback.seek short"`. The command turns `short`, `-short`, `long`, `-long` into seconds. A number still works for people who bind their own.

These stay in the source, because no user gains from them: retry times, decode chunk sizes, limits against damaged files, the size of staging buffers, animation springs, the times of loading marks, the 64 parallel SFTP reads. The time limits of a whole request (120 s) follow `remote.answer_seconds` times six.

## 5. Keyboard and mouse

The rows of the section stand at the top, the list of commands below them. F1 and `?` open the page here with the list on top.

```
+-------------------------------------------------------------------------------+
|  Keyboard and mouse                                         Reset all keys    |
|  Keys like            [ FastMedia                    v ]                      |
|  ...the other rows...                                                         |
|                                                                               |
|  [Q Command or key                    ]  [Press a key]  [All           v]     |
|  Command                     Where          Keys                              |
|  ---------------------------------------------------------------------------  |
|  Next                        Any file       Page Down  Mouse 5            +   |
|                              Pictures       Space  Right  Down  Wheel down +  |
|  Zoom in                     Pictures       +  =  Ctrl+Wheel up           +   |
|  Seek 5 s forward            Video, audio   Right  Wheel right            +   |
|  Delete                      Any file     R Delete  Backspace             +   |
|  Settings                    Everywhere     Ctrl+,  F12                   +   |
+-------------------------------------------------------------------------------+
```

- One line per command, argument and context, 32 px, in a virtual list. Commands with an argument are separate lines with their own title, such as "Seek 5 s forward" and "Turn left". Commands without a key are listed too. "All" filters by context, or shows My changes, Conflicts and Without a key.
- A key cap is `figure` text in a 1 px `line.strong` frame, 22 px high, radius 4, 6 px padding. The user's own have `text`, those of the preset `text.secondary`. Keys are shown as people name them: `+` for `Plus`, `1` for `Digit1`, `Num 1` for `Numpad1`, the signs of the Mac on macOS.
- A click or Enter on a cap opens it for change, Delete removes it, `+` adds one. The reset icon brings the line back to the preset.
- Search by text finds the title, the English title, the name (`nav.next`) and the text of a key ("ctrl k"). "Press a key" waits for one press and shows every line with that key in all contexts, in the order in which they are tried. Esc leaves this mode, a second press replaces the first.

### Capture

A dialog of 480 px:

```
+--------------------------------------------------+
|  Key for "Copy to" in Pictures                   |
|  +--------------------------------------------+  |
|  |                 Ctrl + Right               |  |
|  +--------------------------------------------+  |
|  Press keys. Click, double click or turn the     |
|  wheel inside the box for a mouse key.           |
|  ! Right goes to "Pan, then Next" in Pictures.   |
|                                                  |
|  More: [ ] This place on any keyboard layout     |
|                       Cancel        [ Set key ]  |
+--------------------------------------------------+
```

- The router gives the press to the box before anything else sees it, so Tab, Enter, F12 and media keys can be bound. Esc closes the dialog. To bind Esc or the left click, the More line has both in a menu with a warning.
- Modifiers show while they are held. A chord counts when its last key goes down. One press is one binding: sequences of two are not offered.
- Letters and signs are stored by what they type, digits by place, as `default_keys.toml` does. The box "This place on any keyboard layout" stores `KeyL` for a letter. The key editor must use `Chord::of_key` and its order.
- Left click, right click and the wheel without a modifier can be changed in the viewer. In the browser the left click and the plain wheel are fixed, because the grid could not be used without them.
- Keys that the system takes, such as Alt+F4, Win+L or Cmd+Tab, never arrive. After 3 s without a press the line reads `The system may keep this key for itself.`

### Conflicts

| Case | What the editor says | Buttons |
| --- | --- | --- |
| Same key, same context | `Right already does Next in Pictures.` | Replace, Cancel. "Do both" where the other command can be ignored, which writes a list such as `["view.pan right", "nav.next"]` |
| Same key in a more specific context | `Over videos this key does Seek 5 s forward.` Information only | none |
| Same key in a more general context | `This hides Next, which works in every file.` Information only | none |
| Typed key and place, `1` and `Digit1` | Treated as the same key, as `Chord::overlaps` does | as the first row |
| Two lines in a file edited by hand | Marked with the warning icon, the one that counts named | Keep this one |
| Command that no longer exists | At the end of the list with its name | Remove |
| Last key of Settings, Palette or Back removed | `Without a key, open it from the menu.` | Remove, Cancel |

"Conflicts" in the filter lists the first, fourth and fifth case. Different contexts that share a key are the normal state (Space plays a video and moves on from a picture) and are not listed there. The logic exists in `layer` of `input/keymap.rs`. It needs a public list of entries with context, chord, commands and source, and has to run on a change that is not saved yet.

### Presets

Each preset is a file `shell/input/presets/<name>.toml` with only the lines that differ. Order of search: the user's, the preset, the defaults. `Keymap` gets the middle layer. A line whose command does not exist is left out without a word, as with the defaults.

| Preset | Differs in |
| --- | --- |
| FastStone | Enter in the browser opens full screen, W shows the file in the file manager, E opens it in the first other program, Q and `\` mark, F12 settings, Shift+W and Shift+H fit width and height, C and M copy and move to a folder, digits 1 to 9 choose the folder while that list is open, Alt+I details, hold magnifies, one click switches 100% (sets `viewer.click`) [1] |
| IrfanView | Enter full screen, T thumbnails, X marks and Shift+X takes the mark away, I and P details, E camera data, F next fit mode, Ctrl+H 100%, Shift+L zoom lock, S save as, O open, M minimise, W slideshow, G stops an animated picture, F7 and F8 move and copy, Ctrl+Home and Ctrl+End first and last, Page keys scroll a large picture [2] |
| mpv | Q quits, Enter next file, Page Up and Page Down next and previous chapter with Shift for 10 minutes, Shift+L repeats the file, L sets the loop, Shift+T on top, I details, O shows the time, wheel to the side seeks 10 s. Digits 1 to 8 change contrast, brightness, gamma and saturation once those commands exist, until then they do nothing [7] |

- Choosing one shows first: "18 keys change. Your 3 own changes stay." with Show, which lists old and new. Undo works as for any setting.
- A preset may set `viewer.click`. That is one value outside the keys, and the text says so.
- Export and import of keys go through the file of section 3.

## 6. Command palette

Ctrl+K or Ctrl+Shift+P. 560 px wide, 72 px from the top, a 40 px field and up to 10 rows of 32 px, level 1 with the one shadow. Below 600 px of window width it takes the width less 16 px at each side. It is drawn over everything except a dialog, and the picture behind is not dimmed.

```
+------------------------------------------------------------+
| > sub                                                      | 40
+------------------------------------------------------------+
| Show subtitles                                          V  | 32
| Next subtitle track                                     J  |
| Load subtitle file                            No video open|
| Size of subtitles        Video and audio             100%  |
| Subtitles at the start   Video and audio                >  |
| Subfolders in one sheet  Browser                   Ctrl+B  |
+------------------------------------------------------------+
```

What it lists:

| Typed | Shows |
| --- | --- |
| Nothing | The 5 commands used last that can run now, a line, then the commands of the screen in menu order: 5 for the media type, then the browser or viewer |
| Text | Commands of the current contexts, then settings, then places and pinned folders, then commands of other contexts with the reason why they do not run here. Commands that are only planned come last |
| `@` | Places, servers, pinned and recent folders |
| `/` | Files and folders of the current folder, from the list in memory. "Search below this folder" is the last row |
| `:` and a number | Goes to that position, `:120` for item 120 |

- A command with choices gets one row per choice when text is typed ("Sort by size") and one row with `>` when the field is empty. Enter or Right opens the choices as a second list, Backspace in an empty field goes back. The table is in `commands/choices.rs`. Hidden are commands such as `nav.go_to` and `playback.scrub_to` that mean nothing without a value. Those with `state` `Checked` show a check mark at the left.
- Settings: a toggle shows On or Off and Enter flips it with the palette still open. One with choices opens them as the second list. A slider or list opens the settings page at that row.
- A title that only has the letters in order comes after all better finds. Commands that cannot run come last inside their group, in `text.muted`, with the reason from `CommandState::Disabled` in place of the key. Enter on one keeps the palette open.
- The key at the right is the first one of `Keymap::keys_of` in the active context, as plain `figure` text. The context stands beside the name only when it is another one.
- Matching ignores case and accents, in the language of the program and in English. For each typed word, in this order: whole title, start of the title, start of a word, first letters of words (`nsf` finds Next subtitle file), letters in order with at most 3 gaps. The letters found are in `text` and the rest of the title in `text.secondary`. A title in which a typed word does not occur in any of these ways is left out. Typing mistakes are not guessed.
- Ties: commands that run now, then used recently, then the order of the registry. The list never reorders itself after the answer to a keystroke is drawn.
- Recent commands are 20 names with their argument in `state.toml`, `[palette] recent`. They go with "Forget them when FastMedia closes". Moves such as Next do not count, only what was run from the palette or a menu.
- Keys: Up and Down go round, Page keys move ten, Enter runs, Ctrl+Enter runs and keeps it open, Esc closes. Alt+Enter opens the key editor at the command. A click runs, hover chooses only after the pointer has moved, so a list that appears under a resting pointer keeps its first row.
- It opens in the same frame, without a fade. The index is built once from the registry and the table of settings, about 300 rows. No file or server is asked while typing. With 100,000 names in `/` mode the search runs on a worker, and the old rows stay until the new ones are there.
- For a screen reader it is a field with a list: `Show subtitles, V, 1 of 6`. The number of results is announced 300 ms after the last key.

## 7. First run

There is no wizard. At most three things are ever asked, each as one row on the start view or after the picture is drawn, each with a close button, and each once:

1. "Use the keys of: FastMedia, FastStone, IrfanView, mpv". On the first plain start. People who switch have the habits in their fingers, and the program cannot find out by itself.
2. "Make FastMedia the default viewer". After the fifth file opened from the system. Hidden in portable mode.
3. "Look for new versions once a week?" On the third start, with Yes and No. The default is off, and without the question most people would stay on an old version. Hidden in portable mode and for packages that a store updates.

A fourth choice belongs where it matters and not to the first run: the first server folder without small copies shows once `Making thumbnails here fetches whole files.` with "Only small files" (the default) and "All".

Never asked: theme and accent, language (from the system), animation, graphics chip, hardware decoding, cache sizes and places, history (on, with a switch and Clear in Privacy), HDR, an account, a mail address, a rating, permission to collect data. The program collects none.

A file opened from the system is always shown first. No question appears over it.

## 8. Build batches

`bugs.md`, `locales/en/mod` files made by `gen-text` and the shared files named in batch A of `08-browser-gaps.md` have one owner at a time. S1 has to be merged before or after that batch A, never beside it. Paths as in section 4, `config` is `crates/fm-config/src`.

### Wave 1: side by side

| Batch | Work | Files |
| --- | --- | --- |
| S1. Schema and store | One table per section with all keys of section 4, ready or not. Reset that removes a line, delayed writing, check of the file time on focus, the store that owns the shared settings, all English texts | `config/settings/*.rs`, `config/{file,state,keys,lib}.rs`, `shell/settings/store.rs`, `shell/startup.rs`, `shell/event_loop.rs`, `locales/en/settings.ftl` |
| S2. Kit controls | Toggle, segments, slider with and without stops, swatches, number, path, ordered list, tick list, search field, section list, key cap. Select and TextField without label | `ui/widgets/{toggle,segments,slider,swatches,number,path,list,search,sections,keycap}.rs`, `ui/widgets/{field,menu,mod}.rs`, `ui/controller.rs`, `ui/examples/gallery` |

- S1: Every key goes to the file and back, a value outside its range names its line, and unknown keys and comments survive.
- S1: Changing a value in a text editor and returning to the window applies it without a restart.
- S2: Gallery snapshots exist in dark, light, high contrast, touch and long text for each control.
- S2: Each control works with keys alone, has a name for screen readers, and the wheel over a slider scrolls the page.

### Wave 2: alone

| Batch | Work | Files |
| --- | --- | --- |
| S3. Page and search | `app.settings` with its argument, the `choices` field of `CommandDef` that S8 and S9 both read, `Layer::Page`, rows made from the table, search, reset with undo, the `...` menu, ways in. Empty functions `apply_look`, `apply_browser`, `apply_media`, `apply_engine` with their calls | `ui/settings.rs`, `shell/settings/{mod,page,row,search,undo}.rs`, `shell/settings/apply/*.rs`, `shell/{state,window,menu}.rs`, `shell/commands/{app,def,mod}.rs`, `browser/header.rs`, `viewer/strip.rs` |

- A script opens the page, searches "folder", changes a value with keys, closes with Esc and finds the same picture at the same zoom.
- The ten settings of today work from the page in two open windows at once, and a reset removes the line from the file.

### Wave 3: side by side

| Batch | Work | Files |
| --- | --- | --- |
| S4. Look, viewer, pictures | Sections Appearance, Animation, Viewer, Pictures: rows marked `fixed` or `partly`. Accents, density, contrast, motion of the system | `shell/settings/apply/look.rs`, `ui/theme/*`, `ui/edge.rs`, `shell/window.rs`, `viewer/{mod,camera,image,moves,strip,overlay,edges}.rs`, `shell/transition/*`, `shell/input/gesture.rs`, `fm-platform` |
| S5. Browser and start | Sections General, Browser, Files: rows marked `fixed`. Window size, start folder, language | `shell/settings/apply/browser.rs`, `browser/*`, `ui/grid/*`, `ui/text/*`, `shell/open.rs`, `shell/places/mod.rs`, `shell/startup.rs`, `shell/event_loop.rs`, `fm-instance` |
| S6. Playback and 3D | Sections Video and audio, and 3D, tracks, subtitles, volume and position in the state file | `shell/settings/apply/media.rs`, `crates/fm-video/src/*`, `viewer/{video,audio,model,controls}.rs`, `shell/commands/{playback,model}.rs`, `crates/fm-3d/src/light.rs`, `crates/fm-model/src/*` |
| S7. Engine, servers, storage | Sections Servers, Storage, Privacy, Performance, Advanced: limits, times, memory, counting and clearing | `shell/settings/apply/engine.rs`, `shell/settings/storage.rs`, `engine/*`, `crates/{fm-cache,fm-net,fm-vfs,fm-gpu}/src/*` |
| S8. Keys | Preset layer, list of entries, conflicts on a trial change, the list, capture | `shell/input/{keymap,chord,mod}.rs`, `shell/input/presets/*.toml`, `shell/input/default_keys.toml`, `shell/settings/{keys,capture}.rs`, `ui/widgets/capture.rs` |
| S9. Palette | Overlay, matching, choices, settings, places, recent list | `ui/palette.rs`, `shell/palette/{mod,find,index}.rs`, `shell/commands/app.rs` |

Seams between these batches. S6 makes `playback.seek` and `playback.volume` accept `short` and `long`, and S8 changes the lines in `default_keys.toml` after S6 is merged. S5 owns the switches for each kind of thumbnail and applies them where the browser asks for one, so `engine/thumbs` stays with S7. `browser.video_frame_at` goes to S6 and `performance.video_thumbs` to S7. S4 owns `shell/window.rs`; the others put their code into their own `apply` file.

- S4: Each row changes the picture on screen in the next frame, and a snapshot of every accent passes the contrast test in both themes.
- S4: With reduced motion set in the system, opening a picture fades in 80 ms, and "On" in the settings brings the movement back.
- S5: Size, order, hidden files, window size and language are the same after a restart.
- S5: Turning off each kind of thumbnail shows its icon at once, and turning it on brings the stored thumbnail back without decoding it again.
- S6: A film goes on at its place after a restart, with the chosen languages, volume and subtitle size.
- S6: 4K as the largest picture gives a frame of 3840 x 2160 in the software path, and hardware decoding off reports `no` from mpv.
- S7: A limit of 100 MB brings a larger store below it within a minute while the grid is scrolled.
- S7: Clear brings the shown size to zero, and a file in a private folder leaves nothing in the store or the log.
- S8: Binding, replacing, removing and resetting a key survive a restart, and each preset has a snapshot like `default_keymap.txt`.
- S8: Every line of the conflict table has a test, and capture takes Tab, F12, Mouse 4 and Ctrl+Wheel up.
- S9: The palette answers a key in under 2 ms with all commands and settings, and runs a command, a choice and a toggle by keys alone.
- S9: A command that cannot run shows its reason, and a key changed in the editor shows its new cap at once.

### Wave 4: side by side

| Batch | Work | Files |
| --- | --- | --- |
| S10. Export, import, portable | One file for both, preview of the changes, portable copy | `config/exchange.rs`, `shell/settings/exchange.rs`, `config/paths.rs`, `shell/places/pick.rs` |
| S11. Lists and first run | Saved and trusted servers, default program, about, the three questions | `shell/settings/{servers,about}.rs`, `browser/empty.rs`, `fm-platform` |

- S10: Export on one system and import on another gives the same settings and keys, without folders, servers or names of users.
- S10: An import with a program line leaves that line off until its box is ticked, and Undo restores the state before.
- S11: Forgetting a server's key makes the next connection ask again.
- S11: Each question appears once, never over a picture, and never in portable mode when it writes outside the folder.

Features that come later (deleting, slideshow, documents, history, updates) turn on their own rows: they set the row to ready, add the wiring, and touch no file of the page.

## 9. Decisions for the owner

1. Folder thumbnails begin with up to four pictures. The UI spec shows the first picture inside a folder shape, which is close to `cover`. On servers they are off, because every folder on screen would have to be listed.
2. Five accents are proposed. The UI spec has one. If the program should keep a single colour, drop the row and nothing else changes.
3. "Keep the original when saving" is on and leaves `.bak` files beside photos. The alternative is the app's own folder, which hides them and costs a copy between drives.
4. The update question on the third start is new. The UI spec has the setting off and asks nothing.

## 10. Sources

Read on 28 December 2026.

1. [FastStone change log](https://www.faststone.org/FSViewerDetail.htm)
2. [IrfanView keys, a list kept by users](https://defkey.com/irfanview-shortcuts). The help file of the program was not checked.
3. XnView forum, read through search extracts: [thumbnail quality and size](https://newsgroup.xnview.com/viewtopic.php?p=199546), [keeping the thumbnail store](https://newsgroup.xnview.com/viewtopic.php?p=122177). The page about options without a control has moved and could not be read.
4. [ImageGlass configuration files](https://imageglass.org/docs/app-configs)
5. [nomacs `DkSettings.cpp`](https://raw.githubusercontent.com/nomacs/nomacs/master/ImageLounge/src/DkCore/DkSettings.cpp)
6. [qView `settingsmanager.cpp`](https://raw.githubusercontent.com/jurplel/qView/master/src/settingsmanager.cpp)
7. [mpv `input.conf`](https://raw.githubusercontent.com/mpv-player/mpv/master/etc/input.conf), [mpv manual](https://mpv.io/manual/stable/). The names of the mpv options in section 4 come from general knowledge. Batch S6 should check each against the version in `native/lock.toml`.
8. [IINA `Preference.swift`](https://raw.githubusercontent.com/iina/iina/develop/iina/Preference.swift), [IINA key bindings](https://github.com/lhc70000/iina/wiki/Manage-Key-Bindings)
9. [VLC simple preferences](https://raw.githubusercontent.com/videolan/vlc/master/modules/gui/qt/dialogs/preferences/simple_preferences.cpp), [continue playback in the VLC forum](https://forum.videolan.org/viewtopic.php?p=457554)
10. No official PotPlayer documentation was found.
11. [Eagle themes](https://docs-en.eagle.cool/article/849-user-interface-theme), read through a search extract. The support page about preferences could not be opened.
12. [VS Code settings](https://code.visualstudio.com/docs/configure/settings), [VS Code key bindings](https://code.visualstudio.com/docs/configure/keybindings)

Wharf: `SettingsScreen.kt`, `strings_settings.xml` and the classes in `data/settings`, plus `docs/DESIGN.md`.
