# Browser gaps: build list

Date: 2026-12-28. Area: browsing, thumbnails, grid, sidebar, finding and organising files. Compared with the source of that day, which other people were changing at the same time.

Left out because others are building it: thumbnails for video, audio covers, 3D, folders, PDF and comics; more picture formats; viewer panels; adding connections; the start view.

## 1. State of the code

- `commands/files.rs` is an empty list. Delete, F2, Ctrl+C, Ctrl+X, Ctrl+V, F7, F8 and Ctrl+Shift+N are bound in `default_keys.toml` and do nothing. The same is true for Ctrl+F, Ctrl+L, Ctrl+2, Ctrl+B, Ctrl+I, Ctrl+G, F6 and `\`.
- The engine can already filter by name (`Command::SetFilter`) and list subfolders (`FolderView::subfolders`). Only the interface is missing.
- Nothing watches a folder. `AcceptPending` is empty and F5 is the only way to see a new file.
- The list of disks is read once per run (`places::read`), so a card or USB stick inserted later never shows up.
- Space opens the viewer, exactly like Enter.
- Only the item in focus opens. A selection of five files opens one.
- A thumbnail that failed and one that is still coming look the same: a plate with an icon.
- A file of an unknown kind (`.zip`, `.docx`) is sent to the viewer.
- The scroll bar of the grid reacts to dragging only. A click on its track does nothing.
- Cell size, sort order and hidden files go back to the defaults in every window.
- `SortKey` has `Dimensions`, `Taken` and `Rating`, but the menu offers name, date, size and kind. Capture dates are not read anywhere, so sorting by them needs row 34 first.
- `fm-db` has no code. Marks, ratings, pins and progress need it, or a small file until it exists.

Already there, so not listed below: Ctrl with the wheel, side buttons for back and forward, breadcrumbs, letters that jump to a name, rectangle selection, Shift and Ctrl selection, natural sort, folders first, scroll position kept when going back, files dropped on the window.

## 2. Build list

Now: a user runs into it on the first day. Soon: expected of a browser that replaces FastStone. Later: worth having after that.

S is about an hour for a developer agent, M a session, L several sessions. Paths are short: `shell` is `crates/fm-shell/src`, `ui` is `crates/fm-ui/src`, `engine` is `crates/fm-engine/src`, `vfs` is `crates/fm-vfs/src`, `platform` is `crates/fm-platform/src`, `config` is `crates/fm-config/src`. Many of the files named do not exist yet. Settings are keys of `settings.toml`; "state" means `state.toml`.

### Now

| # | Feature | What the user sees | Who does it | Size | Touches | Setting |
|---|---|---|---|---|---|---|
| 1 | Delete to the trash, with undo | Delete removes the selected files at once and a notice says "12 files moved to the trash", with Undo for 8 seconds. The focus goes to the next file. A drive without a trash asks first. | Explorer, Finder, FastStone | M | `engine/ops/{mod,trash,journal}.rs`, `shell/commands/files.rs`, `ui/widgets/notice.rs` | `files.confirm_trash`, false |
| 2 | Context menu | Right click on a file gives Open, Open with, Show in file manager, Cut, Copy, Copy path, Rename, Delete, Properties. On empty space: Paste, New folder, Sort, Hidden files, Refresh. Right click on a file outside the selection selects it first. | All of them | M | `shell/browser/menu.rs`, `ui/grid/mod.rs` | none |
| 3 | Filter field | Ctrl+F opens a field in the header and the grid shrinks while typing. The status bar reads "38 of 2,014". Esc clears it. "Nothing matches" has a Clear filter button. | Explorer, Bridge, XnView MP, FastStone 7.8 | S | `shell/browser/filter.rs` | none |
| 4 | Filter by kind | A row of choices under the filter field: All, Pictures, Videos, Audio, 3D, Documents, Other, each with its count. Kinds that are not in the folder are missing. Folders stay visible. | Bridge, Eagle, XnView MP | S | `shell/browser/filter.rs`, `vfs/sort.rs`, `vfs/list.rs` | none |
| 5 | Live refresh | A finished download or an export from another program appears within a second. Deleted files go, renamed files keep their selection. If the user has scrolled or selected, a "4 new items" button waits in place of a jump. | Explorer, Finder, FastStone | M | `vfs/watch.rs`, `engine/core/watch.rs`, `shell/browser/additions.rs` | `browser.watch`, true |
| 6 | Rename in place | F2 turns the name under the cell into a field with the part before the dot selected. Enter keeps it, Esc drops it, Tab goes on to the next file. A name that exists is refused under the field. | Explorer, Finder, XnView MP | M | `ui/grid/rename.rs`, `engine/ops/rename.rs`, `shell/commands/files.rs` | none |
| 7 | Copy, cut and paste files | Ctrl+C in FastMedia and Ctrl+V in Explorer copies the files, and the other way round. Cut cells are drawn at half strength until pasted. | Explorer, Finder, FastStone | M | `platform/clipboard.rs`, `shell/commands/transfer.rs`, `engine/ops/copy.rs` | none |
| 8 | Copy and move with progress and conflicts | Work longer than half a second shows "214 of 800, 1.2 GB left" in the status bar with Cancel. When a name exists, a dialog shows both pictures with size and date: Keep both, Replace, Skip, and "for all". | FastStone, Explorer | M | `engine/ops/copy.rs`, `shell/files/{conflict,progress}.rs` | none |
| 9 | Show in file manager | Ctrl+Shift+R opens Explorer, Finder or the Linux file manager with the file selected. On empty space it opens the folder. | FastStone (W), XnView MP, Bridge | S | `platform/open_with.rs`, `shell/commands/external.rs` | none |
| 10 | Unknown files open in their own program | Double click on a `.docx` or `.zip` starts the program that the system has for it. Programs and scripts are only shown in the file manager and are never run. | Explorer, Finder, Bridge | S | `platform/open_with.rs`, `shell/commands/external.rs` | `browser.other_files`, `system`; or `ignore` |
| 11 | Look on Space | Space shows the file large over the grid. Space or Esc closes it, arrows go on through the grid while it is open. With several files selected the arrows stay inside them. | Finder Quick Look, Bridge | M | `shell/browser/look.rs`, `shell/transition` | none |
| 12 | Open the whole selection | Select five files, press Enter: the viewer shows those five and counts "1 / 5 selected". Closing it returns to the folder with the five still selected. | FastStone, Preview | S | `shell/browser/look.rs`, `shell/commands/browse.rs`, `engine/core/sets.rs` | none |
| 13 | Size, sort order and hidden files stay | A new window begins with the cell size, order and hidden files of the last one. | All of them | S | `config/state.rs`, `shell/browser/mod.rs` | state: `browser.size`, `browser.sort`, `browser.descending`, `browser.hidden` |
| 14 | Size slider | A small slider at the right of the header runs through the six cell sizes. The item in the middle of the screen stays there. | Finder, Bridge, Eagle, Google Photos | S | `shell/browser/header.rs` | none |
| 15 | Length and type on cells | Right of the name: `4:12` for video and audio, `PDF`, `CBZ` or `GLB` for documents and models, `RAW` for raw files, `GIF` for moving pictures. It is plain text and never lies over the picture. | Explorer (column), Eagle, Google Photos | S | `ui/grid/caption.rs`, `shell/browser/cell.rs`, `engine/thumbs` | `browser.badges`, true |
| 16 | Sort by the numbers that exist, and folders first | The view menu adds Dimensions, and a "Folders first" tick that can be taken away. | Explorer, XnView MP | S | `shell/browser/header.rs`, `config/state.rs` | state: `browser.folders_first`, true |
| 17 | Hover card | After 500 ms on a cell a small card shows the full name, dimensions or length, size and date. Long names can be read without making the cells larger. | FastStone, Explorer | S | `ui/grid/hover.rs`, `shell/browser/cell.rs` | `browser.hover_card`, true |
| 18 | Damaged files look damaged | A file without a thumbnail for good shows its type icon with a small warning mark, and the hover card says why. A thumbnail that is still coming has no mark. | Bridge, Lightroom | S | `shell/browser/cell.rs`, `ui/grid/caption.rs` | none |
| 19 | Folder tree | A place in the sidebar opens with a caret into its folders, as deep as needed. The tree follows the grid, and Left and Right close and open a branch. | FastStone, XnView MP, Bridge, Explorer | M | `shell/sidebar.rs`, `shell/places/tree.rs` | `browser.tree_follows`, true |
| 20 | Pinned folders | "Pin" in the menu of a folder puts it at the top of the sidebar. Pins can be dragged into an order and unpinned. A pin whose drive is missing turns grey and stays. | Explorer Quick access, Finder, FastStone Favorites | S | `shell/sidebar.rs`, `shell/places/pinned.rs`, `config/pins.rs` | state: `places.pinned` |
| 21 | Disks appear and go | Insert a card and its name shows in the sidebar within two seconds. Pull it out while its folder is open and the grid says "This drive was removed", with a button to the first folder. | Explorer, Finder, FastStone | S | `shell/places/local.rs`, `shell/browser/empty.rs` | none |
| 22 | Drag files out | Drag the selected cells onto a mail, a browser upload field or Premiere. The pointer carries the first thumbnail and the count. Wayland has to wait: `drag` needs GTK on Linux, so Ctrl+C stays the way there. | Explorer, FastStone, Eagle | M | `platform/drag.rs`, `shell/browser/drag.rs` | none |
| 23 | Type a path | Ctrl+L or a click beside the breadcrumbs turns them into a text field. It takes paths, `~`, server addresses and quoted paths from "Copy as path", and completes folder names with Tab. | Explorer, FastStone, Finder (Go to Folder) | S | `shell/browser/path.rs`, `shell/commands/go.rs` | none |
| 24 | New folder | Ctrl+Shift+N makes "New folder" and starts the rename. "New folder with these files" moves the selection into it. | Explorer, Finder | S | `engine/ops/rename.rs`, `shell/commands/files.rs` | none |
| 25 | Copy the path | Ctrl+Shift+C puts the full paths of the selection on the clipboard, one per line. For a server it is the address without the password. | Explorer, FastMedia's own viewer spec | S | `shell/commands/external.rs`, `platform/clipboard.rs` | `files.quote_paths`, false |
| 26 | Subfolders in one sheet | Ctrl+B shows everything below the folder as one grid, with the subfolder in the hover card. A bar says "Including 48 subfolders" with a Stop button while it lists. | IrfanView, Eagle, Bridge, Wharf gallery | S | `shell/browser/filter.rs`, `ui/grid/hover.rs`, `vfs/list.rs` | none, off in each new folder |
| 27 | Empty states with a way out | "This folder is empty" offers New folder and Paste. "8 hidden files" has a Show button. | Files on GNOME, UI spec section 10 | S | `shell/browser/empty.rs` | none |
| 28 | Esc undoes one thing | Esc closes the look, then clears the filter, then the selection. It never closes a browser window. | Explorer, Finder | S | `shell/commands/browse.rs`, `shell/input/default_keys.toml` | none |
| 29 | Working scroll bar | A click on the track goes one page. Shift with a click goes to that place. | Every list on the desktop | S | `ui/grid/scroll.rs` | none |
| 30 | Delete for good | Shift+Delete asks "Delete 3 files for good?" with Cancel focused. It needs no trash and has no undo. | Explorer, FastStone | S | `engine/ops/trash.rs`, `shell/commands/files.rs` | none |

### Soon

| # | Feature | What the user sees | Who does it | Size | Touches | Setting |
|---|---|---|---|---|---|---|
| 31 | List view | Ctrl+2 shows rows with a small thumbnail and columns for name, date, size, dimensions or length, and type. A click on a heading sorts, a drag on its edge sets the width. | Explorer, Finder, XnView MP | M | `ui/list.rs`, `shell/browser/list.rs` | state: `browser.view`, `grid` or `list` |
| 32 | Marks, stars and rejects | `\` marks a file, Alt+1 to Alt+5 give stars, Alt+X rejects. The cell shows them, and marks survive a restart and a rename made in FastMedia. Rejected cells are dimmed. | FastStone (tag, stars), Bridge, Lightroom | L | `crates/fm-db`, `engine/catalogue.rs`, `shell/commands/marks.rs`, `ui/grid/marks.rs` | none; writing XMP is in 05, section 2 |
| 33 | Filter by marks and stars | The filter row adds "Marked", "3 stars and up", "Rejected" and "Not rated". "Select all rejects" and "Trash rejects" ask once with the count. | FastStone 7.6 (Shift with a digit), Bridge | S | `vfs/sort.rs`, `shell/browser/filter_marks.rs` | none |
| 34 | Sort by date taken, dimensions, length | A background reader fetches the facts. While it works the status bar says "Reading dates, 1,204 of 2,000", and the order changes once at the end. | FastStone, XnView MP, Bridge, Eagle | M | `engine/details.rs`, `crates/fm-meta`, `vfs/sort.rs` | none |
| 35 | RAW and JPEG as one item | `IMG_1.CR3` and `IMG_1.JPG` are one cell marked `RAW+JPG`. Delete, move, rename and stars take both. "Split pairs" shows them apart. | FastStone 7.7, FastRawViewer, XnView MP (companion files) | M | `vfs/companions.rs`, `engine/ops/companions.rs` | `browser.raw_jpeg`, `together`; or `apart`, `hide_raw` |
| 36 | Sidecar files travel along | Move `film.mkv` and `film.en.srt` goes too. The same holds for `.xmp`, `.lrc`, and the `.mtl` of an `.obj`. The conflict dialog names them. | FastRawViewer, XnView MP | S | `vfs/companions.rs`, `engine/ops/companions.rs` | `files.move_sidecars`, true |
| 37 | Copy to and move to | F8 and F7 open a list of up to nine folders with a digit each, recent ones below, and "Other folder". A digit sends the selection. Pressing F8 twice repeats the last one. | FastStone, qimgv | S | `shell/files/targets.rs`, `config/targets.rs` | `files.targets`, empty list |
| 38 | Drop onto a folder | Drag cells onto a folder cell, a breadcrumb or a sidebar row: it lights up and the pointer says "Move to Lisbon" or "Copy to Lisbon". Ctrl copies, Shift moves. A folder opens after 800 ms of waiting. | Explorer, Finder, FastStone | M | `shell/browser/drag.rs`, `shell/sidebar.rs` | `files.drop`, `system` (move on one drive, copy to another); `ask` |
| 39 | Hover scrub on video | Move the pointer across a film's thumbnail and it shows frames from start to end, with a thin line and the time. The thumbnail comes back on leaving. | Eagle, Final Cut Pro | M | `shell/browser/scrub.rs`, `shell/media_thumbs.rs`, `crates/fm-video/src/extract.rs` | `browser.hover_scrub`, `local`; or `always`, `off` |
| 40 | View kept per folder | The comics folder stays large and by name, Downloads stays a list by date. "Use for all folders" and "Back to the usual view" are in the view menu. Folders without a choice follow the usual view. | Explorer, Finder | M | `config/folder_views.rs`, `shell/browser/memory.rs` | `browser.remember_folders`, true |
| 41 | Groups with headings | Group by day, month, kind, first letter or size. Headings such as "14 March 2025, 212 items" stay at the top while scrolling, and a click on one selects its items. | Explorer, Finder, Google Photos | M | `ui/grid/{layout,headers}.rs`, `shell/browser/group.rs` | state: `browser.group`, `none` |
| 42 | Preview pane | Ctrl+I opens a pane at the right with the picture and its facts. Several files show the count, total size and range of dates. It can be made wider. | FastStone, Bridge, Explorer, Finder | M | `shell/browser/preview.rs`, `shell/info.rs` | state: `browser.preview`, false |
| 43 | Batch rename | F2 on several files opens a table of old and new names, updated while typing. Parts: text, number, date taken, camera, folder, find and replace. Clashes are red and block the start. Undo restores all names. | FastStone, XnView MP, Bridge | M | `engine/ops/batch_rename.rs`, `shell/files/batch_rename.rs` | state: last pattern |
| 44 | Go to | Ctrl+G opens a field over places, pins and the last 30 folders, filtered while typing. Enter goes there. | Finder (Recent Folders), Wharf "Go to" | S | `shell/browser/go_to.rs`, `config/recent.rs` | `general.history`, true |
| 45 | Next and previous folder | Ctrl+Page Down and Ctrl+Page Up open the next and previous folder beside this one. In a tree of comics that is the next volume. | FastStone, IrfanView | S | `shell/commands/go.rs` | none |
| 46 | Menu behind each breadcrumb caret | A click on the caret after "Photos" lists the folders inside it, with the open one ticked. | Explorer | S | `shell/browser/path.rs` | none |
| 47 | Folders that say what is inside | Under a folder name: "128 items", or the size when known. On a server only if the listing brings it for free. | Finder (Show item info) | S | `engine/folder_facts.rs`, `shell/browser/cell.rs` | `browser.folder_counts`, true |
| 48 | Where I stopped | Films, comics and albums that were begun have a 2 px line under the frame. Finished ones have a small tick. "Mark as not seen" is in the menu. | Wharf, Plex, comic readers | M | `crates/fm-db`, `engine/catalogue.rs`, `ui/grid/marks.rs` | `general.history`, true |
| 49 | Music goes on while browsing | Enter on a song plays it in a bar 48 px high above the status bar: cover, title, seek, next. The grid stays usable. Double click on the bar opens the full view. | Wharf, UI spec section 5 | M | `shell/browser/audio_bar.rs`, `shell/media.rs`, `shell/commands/playback.rs` | `audio.open_in`, `bar`; or `viewer` |
| 50 | Search below this folder | Ctrl+Shift+F looks for names in all folders below and fills the grid while it runs, with a Stop button. Copyparty can answer it itself. Each result can show its folder. | Explorer, Finder, Bridge, Wharf Find | M | `vfs/search.rs`, `shell/browser/search.rs` | none |
| 51 | More ways to select | Invert the selection (Ctrl+Shift+I), select all of this kind, select by pattern such as `*.cr3`, and select what is marked. The menu has all of them. | FastStone, IrfanView, XnView MP | S | `shell/commands/select.rs` | none |
| 52 | Everything by keyboard | F6 goes from grid to sidebar to filter. Arrows move in the sidebar, Enter opens, the Menu key opens the menu at the focused cell. The focus is always visible. | Explorer, Finder | M | `shell/browser/regions.rs`, `shell/sidebar.rs` | none |
| 53 | Where am I in a long folder | While the scroll bar is dragged, a label beside it says the letter, day or size at that place, following the sort. | Google Photos | S | `ui/grid/scroll.rs` | none |
| 54 | Open a folder in a new window | Middle click or Ctrl+Enter on a folder opens it in a second window, also from the sidebar and the breadcrumbs. | Explorer, Finder, browsers | S | `shell/commands/go.rs` | none |
| 55 | Fill the cell | View menu: "Whole picture" or "Square, cropped". Square makes a dense wall of photos. Documents and 3D stay whole. | Google Photos, Finder Gallery, Apple Photos | S | `shell/browser/cell.rs`, `ui/grid/mod.rs`, `crates/fm-scene` | `browser.cell`, `whole`; or `square` |
| 56 | Make a thumbnail again | "Make thumbnail again" in the menu throws away the stored one and tries again. For a folder it also covers what is inside. | Bridge (Purge Cache for Selection), FastStone | S | `crates/fm-cache/src/thumbs.rs`, `engine/thumbs/mod.rs` | none |
| 57 | Thumbnail cache under control | The program can say how much the thumbnails use, clear them, and keep to a limit. The page for it belongs to the settings research; this row is the work behind it. | FastStone, Bridge | S | `crates/fm-cache/src/thumbs.rs`, `engine/thumbs/care.rs` | `storage.thumbnails_mb`, 1024 |
| 58 | Files that are only in the cloud | OneDrive and iCloud files that are not on this computer carry a small cloud. They are not downloaded for a thumbnail. Opening one shows the download. | Explorer, Finder | S | `shell/browser/cell.rs`, `ui/grid/caption.rs` | none |
| 59 | Back to the last folder | A plain start can open the last folder with its scroll position. The start view stays the default. | FastStone (startup folder), XnView MP | S | `config/state.rs`, `shell/browser/memory.rs` | `browser.start`, `start_view`; or `last_folder`, a path |
| 60 | 100,000 files stay smooth | Typing a letter, coming back to a folder and Ctrl+A stay under one frame. The first rows can be used while the rest is listed. | FastStone and IrfanView at 10,000 and more | S | `ui/grid/find.rs`, `shell/browser/memory.rs`, `crates/fm-bench` | none |
| 61 | Properties | Alt+Enter on one or many files, or a folder: full path, size on disk, number of files inside counted while the window is open, dates, read only. | Explorer, Finder (Get Info) | S | `shell/files/properties.rs`, `engine/folder_facts.rs` | none |
| 62 | Trackpad sizes the cells | Ctrl with two fingers, or a pinch, steps through the cell sizes. | Finder, Google Photos | S | `ui/grid/wheel.rs` | none |

### Later

| # | Feature | What the user sees | Who does it | Size | Touches | Setting |
|---|---|---|---|---|---|---|
| 63 | Bursts as one stack | Shots less than a second apart become one cell with a count. A click opens it in place, and the best shot can be put on top. | Lightroom, Bridge (by hand) | M | `vfs/stacks.rs`, `ui/grid` | `browser.stack_bursts`, false |
| 64 | Tabs | Ctrl+T is taken by "always on top", so tabs need a decision on keys first. Each tab keeps its folder, filter and scroll position. | Explorer, XnView MP, Finder | L | `shell/state.rs`, `shell/browser`, `shell/window.rs` | `browser.restore_tabs`, true |
| 65 | Two panes | Two folders side by side, F5 style copying between them. Two windows with row 38 cover much of this. | Total Commander, Directory Opus | L | `shell/browser`, `shell/state.rs` | none |
| 66 | Wall view | Rows of pictures at one height with no gaps for names, across subfolders. | Google Photos, Wharf gallery | M | `ui/wall.rs`, `shell/browser/list.rs` | state: `browser.view`, `wall` |
| 67 | Own order | Drag cells into an order, kept for that folder. "Random order" is beside it. | FastStone (Custom Sort), Bridge | M | `vfs/sort.rs`, `crates/fm-db`, `shell/browser/drag.rs` | none |
| 68 | Collections | A named list of files from any folder or server, shown like a folder. A file added to it stays where it is. | XnView MP, Bridge, Eagle | M | `crates/fm-db`, `engine/core/sets.rs`, `shell/sidebar.rs` | none |
| 69 | Choose the thumbnail | "Use this frame as thumbnail" for a film, "Use as folder picture" for an image in a folder. | Eagle, Wharf shelf | S | `engine/thumbs/care.rs`, `crates/fm-db` | none |
| 70 | Copy from a card | Insert a card, choose a target and a folder pattern such as `2025/03-14`. Only new files are copied and then compared with the card. | Photo Mechanic, FastStone importer | L | `engine/ops/import.rs`, `shell/files/import.rs` | state: last target and pattern |

Rows of other research: slideshow, compare and wallpaper belong to the viewer; the command palette, key list and settings page to settings; stale listings, offline marks, uploads and server trash to remote servers. Duplicates, colour labels, keywords, the storage analyser and batch convert are described in `05-library-editing-documents.md` and stay later.

## 3. Sessions that led to this order

Culling a card of 2,000 photos: insert the card (21), sort by date taken (34), see pairs as one (35), look at one (11), reject and rate (32), show the rejects and trash them (33, 1), move the rest (37). Today the card does not appear in a running program and nothing can be deleted.

Films, songs and pictures in one folder: see what is what (15), show the films only (4), scrub to find the right one (39), play a song and go on browsing (49), see which films were begun (48).

A deep tree of comics: tree (19), pin the shelf (20), next volume (45), progress line (48), large cells only there (40).

Downloads: newest first and kept so (13, 40), new files appear (5), long names readable (17), open the zip and the installer's folder (10, 9), rename, sort into folders and delete (6, 24, 38, 1).

A NAS over copyparty: search on the server (50), item counts only when free (47), hover scrub off unless asked for (39), no trash, so delete asks (1).

## 4. Build batches

Four files would be touched by nearly every row: `shell/browser/mod.rs`, `ui/grid/mod.rs`, `shell/commands/browse.rs` and `default_keys.toml`. Batch A opens them once, adds empty modules with their calls, and adds the commands' keys, texts and settings for all rows marked now and soon. After that these files, `shell/commands/mod.rs`, `shell/event_loop.rs`, `shell/window.rs`, `shell/state.rs`, `config/{lib,settings,state}.rs`, `engine/{lib,message}.rs`, `engine/core/mod.rs`, `vfs/{lib,list}.rs`, `locales/en` and the manifests belong to whoever merges, in small patches.

Inside a wave no two batches share a file. A few files are used again in a later wave, so a wave begins when the one before is merged.

### Wave 1: alone

| Batch | Rows | Size | Files |
|---|---|---|---|
| A. Seams and small fixes | 13, 14, 16, 28, 29 | M | The shared files above, `shell/browser/header.rs`, `ui/grid/scroll.rs`, empty modules for waves 2 and 3 |

- A: Set 256 px, by date, hidden files on; restart; all three are kept. One Esc clears the selection.
- A click on the scroll track moves one page, and every new module is called and does nothing.

### Wave 2: side by side

| Batch | Rows | Size | Files |
|---|---|---|---|
| B. Trash, rename, new folder | 1, 6, 24, 30 | M | `engine/ops/{mod,trash,rename,journal}.rs`, `shell/commands/files.rs`, `ui/grid/rename.rs`, `ui/widgets/notice.rs` |
| C. Copy, paste, conflicts | 7, 8, 37 | L | `engine/ops/copy.rs`, `platform/clipboard.rs`, `shell/commands/transfer.rs`, `shell/files/{conflict,progress,targets}.rs`, `config/targets.rs` |
| D. Menu and other programs | 2, 9, 10, 25 | M | `shell/browser/menu.rs`, `platform/open_with.rs`, `shell/commands/external.rs` |
| E. Filter and empty states | 3, 4, 26, 27 | M | `shell/browser/{filter,empty}.rs`, `vfs/sort.rs` |
| F. Watching | 5 | M | `vfs/watch.rs`, `engine/core/watch.rs`, `shell/browser/additions.rs` |
| G. Look and open several | 11, 12 | M | `shell/browser/look.rs`, `shell/transition`, `engine/core/sets.rs` |
| H. Cells | 15, 17, 18, 47, 55, 58 | M | `ui/grid/{caption,hover}.rs`, `shell/browser/cell.rs`, `engine/folder_facts.rs`, `crates/fm-scene` |
| I. Sidebar | 19, 20, 21 | M | `shell/sidebar.rs`, `shell/places/{tree,pinned,local}.rs`, `config/pins.rs` |
| J. Path and going places | 23, 44, 45, 46, 54 | M | `shell/browser/{path,go_to}.rs`, `shell/commands/go.rs`, `config/recent.rs` |

Row 25 needs text on the clipboard, which egui offers, so D does not wait for C. Row 21 needs the "drive was removed" text, which A puts into `empty.rs`.

- B: Delete three files and press Undo; they are back with their dates on Windows, Linux and macOS.
- Rename to a name that exists is refused, and the old name is unchanged.
- C: Copy in FastMedia and paste in the file manager of each system, then the other way round.
- Cancel in the middle of a move of 500 files leaves each file whole in exactly one of the two folders.
- D: Right click on an unselected file selects it, and "Show in file manager" opens its folder with it selected.
- Double click on a `.txt` opens the system's editor; an `.exe` or `.sh` is shown and not run.
- E: With 100,000 names a letter typed in the filter changes the grid within 50 ms of the last key.
- Videos only, then Esc, restores the full folder with the same focus.
- F: 200 random creates, deletes and renames end in the same set as a new listing.
- A file added while the grid is scrolled moves nothing until the button is pressed.
- G: Space, Right, Space ends on the next item in the grid, and the history has no new entry.
- Five selected files and Enter give a counter of 5 and return to five selected.
- H: A folder with one film, song, PDF, damaged JPEG and cloud file shows the right text or mark for each in a snapshot.
- Scrolling a folder of 100,000 files stays under 4 ms of CPU per frame.
- I: A tree of five levels opens to the current folder, and a restart keeps pins and their order.
- A disk added to a fake list shows within two seconds, and removing the open one shows the message.
- J: Ctrl+L with a quoted path, `~` and a server address goes to each of them.
- Ctrl+Page Down walks through sibling folders in natural order and stops at the last.

### Wave 3: side by side

| Batch | Rows | Size | Files |
|---|---|---|---|
| K. Drag and drop | 22, 38 | M | `platform/drag.rs`, `shell/browser/drag.rs`, `shell/sidebar.rs` |
| L. List view | 31 | M | `ui/list.rs`, `shell/browser/list.rs` |
| M. Dates and facts | 34 | M | `engine/details.rs`, `crates/fm-meta`, `vfs/sort.rs` |
| N. Catalogue, marks, progress | 32, 48 | L | `crates/fm-db`, `engine/catalogue.rs`, `shell/commands/marks.rs`, `ui/grid/marks.rs` |
| O. Pairs and sidecars | 35, 36 | M | `vfs/companions.rs`, `engine/ops/companions.rs` |
| P. Hover scrub | 39 | M | `shell/browser/scrub.rs`, `shell/media_thumbs.rs`, `crates/fm-video/src/extract.rs` |
| Q. Folder memory and size | 40, 59, 60 | M | `config/folder_views.rs`, `shell/browser/memory.rs`, `ui/grid/find.rs`, `crates/fm-bench` |
| R. Preview and properties | 42, 61 | M | `shell/browser/preview.rs`, `shell/info.rs`, `shell/files/properties.rs`, `engine/folder_facts.rs` |
| S. Batch rename | 43 | M | `engine/ops/batch_rename.rs`, `shell/files/batch_rename.rs` |
| T. Music bar | 49 | M | `shell/browser/audio_bar.rs`, `shell/media.rs`, `shell/commands/playback.rs` |
| U. Search below | 50 | M | `vfs/search.rs`, `shell/browser/search.rs` |
| V. Thumbnail care | 56, 57 | S | `crates/fm-cache/src/thumbs.rs`, `engine/thumbs/{mod,care}.rs` |

- K: Drag two cells to the desktop on Windows and macOS: both files are copied and the originals stay.
- Drop on a folder of the same drive moves, and Undo brings the files back.
- L: 100,000 rows are laid out in under 1 ms per frame, and a click on Size sorts by it.
- Changing from grid to list keeps the focus, selection and filter.
- M: 2,000 photos sort by capture date, with files without a date at the end.
- Scrolling stays smooth while the dates are read, and the order changes once.
- N: Rate a file, rename it in FastMedia, restart: the stars are still there.
- Stop a film in the middle: its cell shows the line, and a program killed while writing loses at most the last change.
- O: Delete on a pair moves both files to the trash, and Undo restores both.
- With `apart` the folder shows two cells; `film.en.srt` follows `film.mkv` in a move.
- P: The pointer across a local film shows at least ten different frames, the first within 200 ms.
- Leaving stops the work, and a film on a server is not read with the default setting.
- Q: Two folders keep different sizes and orders after a restart, and a third uses the usual view.
- A typed letter in 100,000 names takes under 4 ms on the interface thread.
- R: One file, five files and a folder each show the right facts in snapshots.
- Counting a large folder can be left at any time without a wait.
- S: Swapping the names `a` and `b` works, and one Undo restores 500 names.
- A clash is shown before the start and nothing is renamed.
- T: A song goes on while the folder changes, and the bar's Next plays the next song of its own folder.
- Closing the bar stops the sound and gives the grid its height back.
- U: Results of a tree with 100,000 files arrive while it is read, and Stop ends it within 100 ms.
- Closing the search returns to the folder with its old scroll position.
- V: "Make thumbnail again" replaces one picture and leaves the others.
- Clear brings the folder of the cache to zero bytes while the grid is open.

### Wave 4: side by side

| Batch | Rows | Size | Files |
|---|---|---|---|
| W. Groups and long folders | 41, 53, 62 | M | `ui/grid/{layout,headers,scroll,wheel}.rs`, `shell/browser/group.rs` |
| X. Culling filters | 33 | S | `vfs/sort.rs`, `shell/browser/filter_marks.rs` |
| Y. Keyboard and selection | 51, 52 | M | `shell/commands/select.rs`, `shell/browser/regions.rs`, `shell/sidebar.rs` |

- W: 100,000 items in 400 groups are laid out in under 1 ms per frame.
- Up and Down cross a heading into the nearest column, and the label at the scroll bar names the right day.
- X: "Rejected" shows only rejects, and trashing them leaves the rest of the folder as it was.
- The filter by stars and the filter by kind work together.
- Y: A script without a mouse opens a place, filters, selects by pattern, opens the menu and trashes the files.
- F6 never lands on a hidden region, and the focus is visible in every snapshot.

First three to take after A: B, D and E. They turn the dead keys Delete, F2 and Ctrl+F into working ones and need nothing from the others.

## 5. Decisions for the owner

1. Row 49: should Enter on a song play it in the bar, or keep opening the full view as today? The table assumes the bar.
2. Row 32: "tag" means a mark here, as in FastStone. The proposal in `05` to say Mark and Keywords avoids confusion.
3. Row 64: tabs or only windows. If tabs, Ctrl+T needs to move away from "always on top".
4. Row 54: the UI spec gives middle click "open in viewer". This list keeps that for files and uses it for a new window on folders.

## 6. Sources

Checked on the web:

- [FastStone feature list](https://www.faststone.org/FSViewerDetail.htm): hover popup, custom sort by drag, date taken, rating and tagged sort, RAW and JPEG pairs, keys 1 to 9, conflict dialog, address bar, search by name, startup folder.
- [FastStone 7.6 ratings](https://www.ghacks.net/2022/04/04/faststone-image-viewer-7-6-improved-performance-and-new-rating-system/)
- [Bridge stacks](https://helpx.adobe.com/bridge/using/stack-files-bridge.html), [Bridge sort and filter](https://helpx.adobe.com/bridge/desktop/organize-and-find-files/organize-files-and-folders/sort-and-filter-files-and-folders.html), [Bridge cache](https://helpx.adobe.com/bridge/desktop/get-started/set-cache-management-preferences.html), read through search extracts.
- [Eagle filter](https://en.eagle.cool/article/479-interface-filter), [Eagle subfolders](https://docs-en.eagle.cool/article/812-show-subfolder-contents), [Eagle hover preview](https://ru.eagle.cool/blog/post/how-to-preview-files-in-eagle), read through search extracts.
- [Quick Look in the Mac guide](https://support.apple.com/guide/mac-help/mh14119/mac), [groups in Finder](https://macmost.com/viewing-by-groups-in-the-mac-finder.html)
- [XnView MP forum on RAW and JPEG](https://newsgroup.xnview.com/viewtopic.php?p=178706): companion files exist, and users still ask for real grouping.
- [`drag`](https://docs.rs/crate/drag/2.1.1/source/src/lib.rs): works with winit on Windows and macOS, needs GTK on Linux. The page read was 2.1.1, the workspace names 2.2.0.
- [`arboard`](https://docs.rs/crate/arboard/3.7.0): has file lists. Whether it can say "cut" as well as "copy" was not checked, and batch C should do so first.

From general knowledge and not checked: details of Explorer, Google Photos, Lightroom, Photo Mechanic, Final Cut Pro, Plex, Total Commander and Directory Opus. Wharf was read from its README and roadmap. No size in this list was measured.
