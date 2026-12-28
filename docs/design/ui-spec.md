# FastMedia UI and interaction spec

Status: first draft, December 2026. Nothing here has been built or measured. Timing figures are targets.

All sizes are logical pixels (px) at 100% UI scale unless marked "physical". On macOS, Ctrl in this file means Cmd, except where a key is marked "Ctrl on every OS". Alt means Option.

## 1. Direction

Product: a desktop viewer for people who go through folders of photos, clips, recordings and models, on their own disks and their own servers.

Character: quick, exact, dark-room quiet.

World: contact sheets on a light table. The neutral greys come from the print viewing booth. The one accent is the yellow grease pencil (chinagraph) that picture editors use to mark a frame.

Moment: the contact sheet. A folder is a sheet of whole, uncropped frames, and the chosen frame has a yellow line drawn round it.

Signature: the frame counter. Position in the set (`37 / 412`) is written the same way, in fixed-width figures, in the title strip, the full screen status line, the browser status bar and the compare view.

Concept: the chrome is the table and the media is the only thing lit.

### Principles

1. The media gets the window. In the viewer the only permanent chrome is a 32 px title strip in the same colour as the canvas, and full screen has none.
2. The first pixels belong to the file. A file opened from the OS is drawn without waiting for the folder listing, the browser or any server.
3. Input is answered on the next frame. If the content is late, the counter and the name still change at once.
4. Nothing moves the media except the user. Opening, closing, zooming and changing the layout are the user's actions, and the media may move to its new place because of them. Panels overlay it, and bars, notices and loading marks never resize it.
5. The same key moves to the next item in every media type. Page Down always means next and Page Up always means previous.
6. Everything has a place in the right click menu and the command palette. Hidden panels are a faster route to commands that can also be found there.
7. A remote file is a file. It uses the same grid, viewer and keys, and it additionally shows whether it is fetched, cached or out of reach.
8. The app never writes to a file without a save command.

### Excluded

Gradients, blur behind panels, glow, coloured shadows, cards inside cards, pill badges, emoji or text characters used as icons, scaling on hover, movement that overshoots after a click, stretching or distorting media, skeleton shimmer, splash screens, toolbars with more than 10 visible controls, news or tips on launch.

## 2. What was studied, and what is taken

| App | Taken | Changed or left out |
| --- | --- | --- |
| FastStone | Four edge panels in full screen, press and hold to magnify, middle click between browser and full screen, side buttons for previous and next, compare up to 4 with an overlay, C and M for copy and move to folder, X crop, L and R rotate, 1 to 9 for destinations | The dense classic toolbar and the permanent preview pane |
| IrfanView | Space and Backspace, Enter for full screen, T for thumbnails, 1 to 6 for fit modes, H and V flips, F7 and F8, N for the text line | Left drag selection (kept only in the crop tool) |
| qView | A window that is an image and a title bar | No browsing |
| nomacs | Linked pan and zoom between images | Links between separate windows |
| mpv | Seek, speed, frame step, track, delay, volume and loop keys, double click full screen, cursor-centred zoom | Digits for contrast and brightness, Q as quit |
| IINA | A floating controller, 2.5 s hide delay, thumbnail preview while scrubbing (off for remote files by default) | Draggable controller |
| Quick Look | Space to look at a selected file, arrows while looking | A separate preview window |
| Bridge, Eagle | Metadata beside the grid, adjustable thumbnail size | Import into a managed library |
| Sketchfab, model-viewer, Blender | Left drag orbit, right drag pan, double click to focus, Alt drag to turn the light, numeric pad views, `.` to frame the selection | Edit modes and first person walk mode |
| Wharf (the owner's Android app) | Library opens on what was in progress, Places holds disks and servers in one list, one accent, flat lists, certificate approval, no layout shift | The floating navigation pill (reason in section 5) |

FastStone's site confirms the four edges, and reviews name thumbnails, image properties and a control bar among the panels. The assignment of panels to edges in section 4 is this spec's own decision. Key claims were checked against FastStone's change log, a third-party list of IrfanView keys, mpv's `input.conf`, and the source of IINA and model-viewer. Blender's manual refused automated access, so its keys come from general knowledge. Sources are at the end.

## 3. Windows and modes

FastMedia uses one window with two modes, Viewer and Browser. The two modes share the current folder, sort order, selection, decoded images and undo history.

Reason: moving between a grid and an image is the most frequent action in this kind of app, and one window lets the chosen frame grow into the viewer and return to its place, with nothing to place, focus or lose behind another window. The new mode takes input from the first frame. It also gives the two modes one GPU device and one cache.

Users who want a grid on one monitor and an image on another use "Follow selection in new window" from the palette or window menu. The new window is a viewer that shows whatever is selected in the browser. This is a phase 2 feature.

### Which mode opens

| Started by | Opens |
| --- | --- |
| Double click on a file in the OS | Viewer on that file. The rest of the folder is listed in the background. |
| Several files from the OS | Viewer on the first file. The set is those files only, and the counter reads `1 / 5 selected`. |
| A folder from the OS or command line | Browser on that folder |
| App icon | Browser on Library |
| A second file while FastMedia runs | The last used window, if it is an idle viewer. A new window if that window is a browser, is playing, is comparing or has unsaved edits. |

Reason for the last row: replacing a picture matches viewer habits, while replacing a film or a browsing position loses the user's place. A setting forces "always new window" or "always same window".

### Moving between modes

| From | To | Input |
| --- | --- | --- |
| Browser | Viewer | Enter, double click, or middle click on an item |
| Browser | Look (temporary viewer) | Space. Space or Esc returns, arrows move through the grid while looking |
| Viewer | Browser | T, middle click, or click the folder name in the title strip |
| Viewer | Full screen | Enter, F, F11, or double click on the media |

Returning to the browser selects the item last viewed and scrolls it into view only if it is off screen. The scroll is instant and happens before the closing movement starts. The item's place in the grid stays empty while the item is open or moving.

Every way of opening an item from the browser, including Enter and Space, uses the opening morph described in section 12. A setting turns the morph off for keys.

Esc removes one layer per press, in this order: menu or dialog, active tool, pinned panel focus, full screen, viewer. The last step returns to the browser if the viewer came from it, and closes the window if the file came from the OS. Reason: both FastStone users (Esc goes back) and IrfanView users (Esc exits) get the result they expect from how they arrived.

### Window rules

- Default size is 1200 x 800. Minimum is 480 x 320. Size, position, monitor and maximised state are restored per mode of launch. Wayland does not tell an app its position, so only size and state are restored there.
- The window never resizes to the image by default. Reason: a stable window keeps the pointer over the same target through a folder. The setting "Resize window to image" exists for IrfanView users.
- The window is shown when the first frame is ready or after 100 ms, whichever is first. Its first painted frame uses the canvas colour, so there is no white flash. The first frame shows the media and a plain title strip. Names and buttons join on the next frame.
- "Always on top" is `Ctrl+T`.

### Title strip per OS

The title strip is 32 px high in the viewer and 40 px in the browser. The app draws it.

| OS | Treatment |
| --- | --- |
| Windows 10 and 11 | App-drawn strip with minimise, maximise and close at the right, 46 px wide each and the full strip height. Snap layouts, Alt+Space, double click to maximise, drag to restore and 6 px resize borders must behave natively. |
| macOS | Transparent native title bar with full size content. Native traffic lights, inset 12 px from the left. Native full screen. The menu bar carries all commands. |
| Linux, Wayland and X11 | Server-side decorations when the compositor offers them, with the strip kept as the app's own header under them. Otherwise app-drawn controls placed on the side the desktop is configured for, with an 8 px corner radius. Dropping files on a native Wayland window arrives with a later window library release. |

Reason for drawing it: a system-coloured bar next to a photograph is brighter than most photographs.

Viewer strip content, left to right: folder name (button, opens the browser), file name (centred, middle truncated, extension always kept), then counter, pixel size and zoom. When the pointer has been still for 2 s, only the file name and counter stay. The strip can be hidden in windowed mode with `Ctrl+Shift+H`; it then overlays the top edge on hover.

## 4. Viewer

### Windowed

```
+------------------------------------------------------------------------------+
| Lisbon        DSC_0412.jpg      37 / 412   6000 x 4000   21%       _  []  X  | 32
+------------------------------------------------------------------------------+
|                                                                              |
|                                                                              |
|                       (media, fitted, centred)                               |
|                                                                              |
|                                                                              |
|                                                                              |
|                                                                              |
+------------------------------------------------------------------------------+
```

There are no borders, padding or panels at rest. Fitted media touches the canvas edges.

### Full screen, with all four edges drawn at once for reference

Only one unpinned panel shows at a time. The bottom bar may show with a side panel.

```
+------------------------------------------------------------------------------+
| Lisbon        DSC_0412.jpg      37 / 412   6000 x 4000   21%       _  []  X  | 32
| [ ] [ ] [ ] [ ] [=37=] [ ] [ ] [ ] [ ] [ ] [ ] [ ] [ ] [ ]                   | 96
+-----------------+--------------------------------------+---------------------+
| Tools       240 |                                      | Info            320 |
|                 |                                      |                     |
| Rotate left   L |                                      | DSC_0412.jpg        |
| Rotate right  R |                                      | 14 Mar 2025, 18:22  |
| Crop          X |              media                   | 6000 x 4000, 24 MP  |
| Resize   Ctrl+R |                                      | 11.8 MB, JPEG, sRGB |
| Adjust        A |                                      | f/2.8  1/250  35 mm |
| Copy to       C |                                      | [histogram]         |
| Move to       M |                                      | [map link if GPS]   |
|                 |   +------------------------------+   |                     |
|                 |   |  -  21%  +  Fit  L  R  ...   |   |                     |
|                 |   +------------------------------+   |                     |
+-----------------+--------------------------------------+---------------------+
```

| Edge | Panel | Size | Key |
| --- | --- | --- | --- |
| Top | Title strip and filmstrip | 128 high in total | Shift+T |
| Left | Tools for this media type | 240 wide | Shift+E |
| Right | Info | 320 wide, resizable 280 to 480 | I |
| Bottom | Controller for this media type | 48 or 88 high, at most 880 wide, 12 above the edge | Shift+B |

Reason for the bottom assignment: video users look for the timeline there, so every media type puts its controller there. The filmstrip takes the top, which keeps the two horizontal bars apart.

### Edge behaviour

- In full screen the trigger zone is the outer 4 px of the screen. In a window it is the inner 24 px, because a pointer passes through a window's edge easily.
- A panel appears after the pointer has been in the zone for 80 ms. It stays while the pointer is inside it or within 24 px of it, and hides 300 ms after the pointer leaves.
- A zone is inactive while a mouse button is down, during a pan, and for 500 ms after entering full screen.
- When a second monitor touches an edge, that edge's zone grows to 12 px.
- Each panel has a pin button (24 px, top corner). A pinned side panel or filmstrip takes space and the media refits. An unpinned one overlays. Pin state is stored separately for window and full screen.
- Panels opened by key stay until the key is pressed again or Esc.
- "Edge panels" can be turned off in settings. Keys and menus still open them.

### Filmstrip

The strip is 96 px high. Frames are 72 px high, keep their aspect ratio between 48 and 128 px wide, and sit 8 px apart. The current frame has the 2 px accent outline and is kept centred without animation. The wheel over the strip scrolls it, and a click opens the item. A 2 px bar under the strip shows the position in the set. It loads only visible thumbnails plus one screen each side.

### Status line

The browser has a permanent status bar. The windowed viewer uses its title strip instead. In full screen, N cycles the overlay text at the lower left: off, name and counter, full. "Full" adds pixel size, zoom, date and exposure. The default is off, with name and counter shown for 1500 ms on entering full screen and after each item change by wheel or key. Text sits on a solid overlay plate (section 11), 24 px high.

### Info panel

Rows are label left (96 px, secondary text) and value right (primary text, selectable). Groups are separated by 16 px of space. Empty groups are omitted. A click on a value copies it, and the row then reads `Copied` for 1000 ms.

| Type | Groups in order |
| --- | --- |
| Image | File, Picture (size, depth, colour profile, HDR), Camera, Histogram, Place, Rating and tags, Embedded text |
| Video | File, Video track, Audio tracks, Subtitles, Chapters, Playback (decoder, dropped frames, buffer) |
| Audio | File, Tags, Stream, Cover, Lyrics when present |
| 3D | File, Geometry (meshes, vertices, triangles), Materials and textures, Animations, Bounds in file units |
| Remote file | The groups above, then Source (place, path, cached size, last checked) |

### Navigation behaviour

- The order is the browser's sort order. For a file opened from the OS it is natural name order, because file managers do not report theirs reliably.
- At either end, the first press shows `Last item` in the status line. A second press within 1500 ms wraps round. Reason: users notice the end of a folder and can still loop.
- On a key press the counter and name change in the same frame. For a file opened from the OS, a press before the folder listing is ready waits for up to 1 s. After that it moves within the files found so far, and the counter reads `37 / 412+` until the listing is complete. The picture comes from the best source ready: decode at window size, embedded preview, thumbnail, then the previous picture for up to 100 ms, then the empty canvas with the name.
- While a key is held, the app shows previews at the key repeat rate and starts the decode at window size 80 ms after the last change. Full resolution is decoded when the zoom needs it, or after 250 ms at rest on machines with 8 GB of memory or more.
- At rest or when stepping slowly, the decoder keeps 3 images ready in the direction of travel and 2 behind. At 2 to 8 images per second it keeps 4 ahead and 1 behind, and while a key is held it keeps 8 previews ahead. With remote files it keeps 2 ahead and 1 behind.
- Fit mode carries over from image to image. Manual zoom and pan reset unless zoom lock (`Ctrl+Shift+L`, as in FastStone) is on.

## 5. Browser

```
+------------------------------------------------------------------------------+
| <  >  ^   nas / Photos / 2025 / Lisbon        [Filter       ]  Sort  o---  X | 40
+------------------+----------------------------------------+------------------+
| Library          |  +------+  +------+  +======+  +-----+ | (preview)        |
|                  |  |      |  |  ||  |  |      |  |     | |                  |
| Places         + |  |      |  |  ||  |  |      |  |     | | DSC_0412.jpg     |
|  v Local         |  +------+  +------+  +======+  +-----+ | 14 Mar 2025      |
|    Pictures      |  0410.jpg  0411.jpg  0412.jpg  0413.mp4| 6000 x 4000      |
|    Downloads     |                                   0:42 | 11.8 MB          |
|  v nas       (o) |  +------+  +------+  +------+  +-----+ |                  |
|    v Photos      |  |      |  |      |  |      |  |     | |                  |
|      2024        |  |      |  |      |  |      |  |     | |                  |
|    > 2025        |  +------+  +------+  +------+  +-----+ |                  |
|  > media-vps (-) |  0414.jpg  0415.jpg  0416.glb  0417.jpg|                  |
+------------------+----------------------------------------+------------------+
| 37 / 412   3 selected, 34.1 MB        nas: connected       2 transfers  48% | 24
+------------------------------------------------------------------------------+
```

| Region | Size | Default |
| --- | --- | --- |
| Header | 40 high | Always shown |
| Places sidebar | 240 wide, resizable 180 to 400 | Shown. F9 toggles. |
| Grid | The rest, with 16 padding | |
| Preview and info | 320 wide, resizable 260 to 560 | Hidden. `Ctrl+I` toggles. |
| Status bar | 24 high | Shown |
| Audio bar | 48 high, above the status bar | Only while audio plays |

The preview starts hidden because Space shows the file at full size, and the space is worth two more columns.

Below 800 px of window width the sidebar becomes an overlay opened with F9, and the preview pane is unavailable.

### Navigation: sidebar instead of the Wharf pill

The browser uses one sidebar with Library at the top and Places below it. Reason: on a phone the pill saves scarce width, while a desktop window can show the folder tree permanently, and people moving between folders need the tree. The pill's job (say where you are, jump elsewhere) goes to the path bar and to "Go to" (`Ctrl+G`), a list of Library, places, pinned folders and recent folders that filters as you type.

### Library

Library is the page the app opens on. It is a list of rows on the plain background, in this order:

1. Continue: up to 6 unfinished items as frames 208 wide. A video shows its frame, time left and a 2 px progress line. An album shows its cover and track. A folder shows its last viewed picture and `37 / 412`.
2. Pinned: folders the user pinned, any place.
3. Recent folders: 12 at most, with the place name as secondary text.

There are no counts, greetings or suggestions. A setting turns history off, clears it, and excludes chosen folders or places from it.

### Places

One tree holds local folders and servers. A place row is 28 px high: disclosure arrow, icon, name, state mark at the right. "Local" lists the user's Pictures, Videos, Music, Downloads and all volumes. Right click offers Pin, Edit connection, Disconnect, Clear cache, Remove. Places can be dragged to reorder.

### Grid

- Cells have a fixed size and hold the whole, uncropped frame, bottom aligned to a common baseline. Reason: cropping hides what the user is trying to pick, and fixed cells never shift when a thumbnail arrives.
- Thumbnail box sizes are 96, 128, 160, 208, 256 and 320. The default is 160. `Ctrl` + wheel, `Ctrl` + plus and minus, or the header slider changes it, and the item under the pointer keeps its place. Stored thumbnails are 320 px on the long edge. A 640 px version is made only when a cell needs more physical pixels than that.
- The gap is 16. The name sits 6 px under the frame on one line, 13 px, middle truncated. At 208 and larger there is a second line with date or size, following the sort.
- Folders show a folder icon with the name. A folder of pictures shows its first frame inside the folder shape at 128 and larger.
- Selected: 2 px accent outline, 3 px outside the frame, and the name in primary text at weight 600. Focused only: 1 px outline in `line.strong`. Hover: name turns to primary text.
- Tagged: a 3 px accent bar on the frame's left edge. Rated: the number and one star icon after the name. Tags and ratings are kept in the app's local catalogue, and the files stay unchanged.
- Video shows its length, audio its length, 3D its extension, multi-page and animated files their frame count. This is plain 12 px text at the right of the name line, with no badge over the picture.
- An item without a thumbnail yet shows a plate in its average colour when that is known, otherwise its type icon at 32 px, centred, on the panel colour. The thumbnail replaces it with no fade.
- View modes are Grid (`Ctrl+1`) and List (`Ctrl+2`). List rows are 28 px high with a 24 px thumbnail and sortable columns: name, date, size, dimensions or length, type, rating.
- Letters typed in the browser jump to a name. The jump text clears after 1000 ms. Because of this, single letter commands exist only in the viewer.
- The filter field (`Ctrl+F`) filters by name as you type. Typed terms such as `type:video`, `rating:3`, `tag:yes` and `>10mb` work in it, and its menu lists them.
- "Include subfolders" (`Ctrl+B`, as in IrfanView) flattens a tree into one sheet.
- Hidden files toggle with `Ctrl+H`.

Selection follows the OS: click, Ctrl click, Shift click, drag a rectangle from empty space, `Ctrl+A`. A drag that starts on an item drags files out to other apps or into another place. Known limit: on Linux, dragging out to other apps arrives with a later window library release. Until then `Ctrl+C` copies the files for pasting into another app.

Copy, move, rename, delete and new folder work in the browser. Delete sends local files to the OS trash with no question and shows an Undo notice for 8 s. Servers without a trash get a confirmation that names the file and the place, with Cancel focused.

## 6. Media types

The controller at the bottom is one component with different contents. It appears when the pointer reaches the bottom edge, and for video and 360 video on any pointer movement in the canvas. For audio it is always visible.

### Image

Controller (48 high): zoom out, percentage (click to type), zoom in, fit menu, rotate left, rotate right, compare, slideshow, more.

Fit modes, using IrfanView's full screen numbers:

| Key | Mode |
| --- | --- |
| 1 | 100%, one image pixel to one physical screen pixel |
| 2 | Fit, large images only. Small images stay at 100%. Default. |
| 3 | Fit all, small images grow |
| 4 | Fill the window, cropping the overflow |
| 5 | Fit width |
| 6 | Fit height |

- 100% ignores UI scale and display scaling, because the reason to press 1 is to judge sharpness.
- The range is 2% to 6400%. One wheel notch multiplies by 1.25. The zoom is centred on the pointer, or on the window centre from the keyboard. It passes exactly through 100% and the fit size. Steps from the wheel or a key are smoothed for 120 ms (section 12), and the point under the pointer stays fixed throughout.
- Pan has no inertia for a mouse. The image edge stops at the window edge; an axis that fits stays centred.
- Press and hold the left button for 180 ms on a fitted image: the point under the pointer shows at 100% in the whole window. Moving pans, releasing returns. This is FastStone's magnifier without its floating lens, so the whole window is used for checking focus.
- A fitted image is resampled to its exact size on screen with a Lanczos filter in linear light. While zooming or panning below 100% the app uses a filtered mip chain, and after 150 ms at rest the Lanczos version blends in over 80 ms. Upscaling is bicubic below 400% and nearest neighbour from 400% up, with one physical pixel of blending at pixel edges. A setting picks smooth or sharp for all sizes.
- From 800% a pixel grid shows: 1 physical px lines at 24% black next to 24% white, so it reads on any colour. From 4800% each pixel shows its value in hex. `Ctrl+'` toggles the grid.
- Transparency shows a checkerboard of 8 px squares, `#4A4A4A` and `#5A5A5A` in dark, `#D6D6D6` and `#C6C6C6` in light. Shift+K cycles checkerboard, black, white, canvas.
- The app applies embedded colour profiles and the display profile. HDR images use the display's HDR range on Windows and macOS when the display is in HDR mode at app start, and are tone mapped otherwise. Moving the window to an HDR display later shows "Restart in HDR" in the info panel. Known limits: HDR images are tone mapped on Linux, and on Wayland the app outputs sRGB and leaves the display profile to the compositor. The info panel says which output is in use.
- Orientation metadata is applied on load.
- Fit width with a tall image turns the wheel into a scroll. A notch at the bottom edge goes to the next image.

Light editing: rotate, flip, crop, resize, adjust (exposure, contrast, saturation, temperature, sharpen). Each opens in the left panel and previews on the canvas. Edits stay in memory while the user moves through the folder. A strip above the controller says `Rotated right` with Save and Discard. `Ctrl+S` writes the file, `Ctrl+Shift+S` writes a copy, `Ctrl+Z` steps back. Closing the window with unsaved edits asks once, with a list of the files.

Animated images loop as the file says. `G` pauses, `,` and `.` step frames. The controller gains a frame counter and a 4 px scrubber. Multi-page images use `Ctrl+Page Up` and `Ctrl+Page Down`.

Slideshow (`S`) runs full screen with 5 s per item and plays videos to the end. Space moves on, the wheel over the controller changes the interval, and Esc stops. Transitions are cuts.

### Compare, 2 to 4 images

Select 2 to 4 items and press `Ctrl+K` then "Compare", or use the right click menu. `B` in the viewer compares the current image with the next one.

```
+------------------------------------------------------------------------------+
| Compare   3 of 412                  linked   21%                   _  []  X  | 32
+-------------------------+-------------------------+--------------------------+
|                         |                         |                          |
|          A              |           B             |           C              |
|                         |                         |                          |
| 0411.jpg  f/2.8 1/250   | 0412.jpg  f/2.8 1/200   | 0413.jpg  f/4 1/125      | 24
+-------------------------+-------------------------+--------------------------+
```

- Two images split side by side, or stacked when both are wider than 2:1. Three sit in a row. Four form a 2 by 2 grid. Panes are 2 px apart.
- Pan and zoom are linked by relative position. Holding Alt moves only the pane under the pointer and keeps the new offset. `Shift+L` turns the link off.
- Tab moves the active pane, which has the 2 px accent line on its caption. Left and Right replace the image in the active pane. P tags it. Delete trashes it and loads the next one.
- `O` lays the right image over the left while held. `D` shows the difference of two panes. A and B captions show only the exposure values that differ.

### Video

```
+------------------------------------------------------------------------+
| 12:04  =========|==========-----------------------|--------- 1:42:10   | 24
| |<  >  >|   vol ====o--    1.0x    Subtitles  Audio  Chapters  ...  [] | 40
+------------------------------------------------------------------------+
        88 high with 12 padding, at most 880 wide, 12 above the edge
```

- The controller hides 2000 ms after the pointer stops, together with the pointer. It stays while the pointer is over it or a menu is open. It hides when paused too, so a paused frame can be studied.
- Timeline: a 4 px line in a 24 px hit area that becomes 6 px on hover. Played part in accent, cached part in `text.muted`, the rest in `line`. Chapters are 2 px gaps in the line. A-B loop points are 2 px marks 12 px high.
- Hover shows a preview 160 px wide above the pointer with the time and chapter name under it. Local previews are decoded at intervals of duration / 200, at least 2 s apart, nearest first to the pointer. Until a frame is ready only the time shows. Remote files show only the time by default, since each preview costs requests. A setting turns their previews on.
- Dragging the timeline seeks to keyframes while moving and to the exact time on release. A click seeks exactly.
- Left time toggles milliseconds, right time toggles total and remaining.
- Subtitles menu: Off, each track by language and title, second track, Load file, delay (0.1 s steps), size, position. Audio menu: tracks, delay, output device. Each menu is one level deep and at most 320 wide.
- Speed: click opens 0.25, 0.5, 0.75, 1, 1.25, 1.5, 2, 3 and a slider. Pitch is corrected.
- Playback and sound start as soon as the first frame is ready, which can be while the item is still growing into the viewer. Position is remembered when more than 60 s and less than 95% has been watched, and playback resumes there with a `Resumed at 12:04` notice that has a "Start over" button.
- At the end the last frame stays. "Play next video" is a setting, off by default, and on when the video was opened from an audio or video queue.
- Volume and seek changes by key show a 24 px text plate at the top left for 800 ms, for example `Volume 65%`. No large centre icons.
- Leaving the viewer pauses video, and its last frame shrinks back to the grid.
- Known limit: when the GPU cannot take frames directly from the decoder, video is drawn at 1920 x 1080 at most and the info panel shows `Software video path`.
- A stalled stream shows `Buffering 40%` in that same plate, after 400 ms.

### Audio

```
+------------------------------------------------------------------------------+
| Live 1998     03 Night Train.flac      3 / 11                      _  []  X  |
+------------------------------------------------------------------------------+
|   +--------------------+     Night Train                                     |
|   |                    |     Artist, Album (1998)                            |
|   |    cover, 320      |                                                     |
|   |                    |     1  Opening            4:12                      |
|   |                    |     2  Second Street      3:58                      |
|   +--------------------+     3  Night Train        5:31   (current)          |
|                              4  ...                                          |
|   .:|||:..:||||||:...:||:. | ..::||||::...:|||||:..::.                       |
|   2:14                                                            5:31       |
|   |<  >  >|    shuffle  repeat     vol ===o--     1.0x                        |
+------------------------------------------------------------------------------+
```

- The cover is square, up to 480, with a 2 px radius. With no cover the audio icon sits at 48 px on the panel colour. No colours are taken from the cover, so the surface stays neutral next to other media.
- The waveform is 64 high, drawn from decoded peaks in 2 px bars with 1 px gaps, played part in accent. It fills in as peaks are computed. Remote files use the plain video timeline until fully cached, because a waveform needs the entire file.
- The queue is the folder's audio files in sort order. Items dropped on it or sent with `Ctrl+Shift+Enter` are added. Drag reorders. Removing an item from the queue never touches the file.
- Playback is gapless between queue items and continues when the user opens the browser or an image. The browser then shows the 48 px audio bar: cover 32, title, previous, play, next, timeline, close. Opening a video pauses it.
- System media keys and the OS media panel control it.
- Synced lyrics from an `.lrc` file replace the queue when `Y` is pressed.

### 3D

Controller (48 high): shading menu, environment menu, wireframe, grid, reset view, projection, then play, clip menu and timeline when the file has animation.

- The model is framed on load: three quarter view (35 degrees round, 20 degrees up), bounding sphere filling 80% of the shorter side, 35 degree field of view.
- Left drag orbits. A drag of the full viewport height turns 360 degrees, as in model-viewer. Pitch stops at 89 degrees. Right drag or Shift + left drag pans. The wheel dollies toward the pointer by 10% per notch.
- Double click on the model moves the pivot there and frames that part. Double click on the background frames all. This replaces full screen on double click for 3D only; F and Enter still do that.
- Alt + left drag turns the environment light.
- Shading modes, cycled with `M`: Material, Clay (matte `#B0B0B0`), Normals, UV checker. `W` overlays wireframe on any of them, 1 physical px, `#1A1A1A` on light surfaces and `#D0D0D0` on dark.
- Environments, cycled with `E`: Neutral studio (default), Daylight, Overcast, Side light. All are colour neutral except Daylight. They light the model; the background stays the canvas colour unless "Show environment" is on. Four 256 px cube maps keep the download small.
- The ground grid is off by default. When on (`G`) it uses file units with a label such as `1 square = 10 mm`.
- Animation autoplays its first clip and loops. Space pauses.
- Up axis comes from the format. Where the format does not say, STL is read as Z up and OBJ and PLY as Y up. `U` switches it.
- Stats: vertices, triangles, materials, texture memory and frame time in the info panel.
- The view renders only when something changes. An idle model uses no GPU time.
- Missing textures or buffers show the model with a notice `3 textures not found` and a "Show list" button.

### 360 and stereo

- Files with panorama metadata open in 360 view at 90 degrees field of view. File names containing `_360`, `_180`, `_sbs` or `_tb` are treated as hints: the file opens flat with a notice `Looks like a 360 picture` and a "View in 360" button. Reason: a wrong guess on a name distorts an ordinary picture.
- Drag looks around, the picture following the pointer. The wheel changes the field of view from 30 to 120 degrees. Arrow keys turn 15 degrees, Home recentres.
- For 360 video the wheel also changes the field of view, and volume moves to 9 and 0.
- `P` cycles projection: Flat, 360, 180, Cube map. Shift+P cycles stereo: Mono, Side by side, Top and bottom. Stereo files show the left eye by default. Right eye, anaglyph and swap eyes are in the menu.
- A 24 px compass at the bottom right shows the direction. A click on it recentres.

## 7. Remote places

### Add a connection

`+` in Places or "Add a place" in the palette opens a dialog 480 wide.

```
+--------------------------------------------------+
| Add a place                                   X  |
|                                                  |
| Address                                          |
| [ https://nas.local:3923/photos               ]  |
| copyparty server found                           |
|                                                  |
| Type      [ copyparty              v ]           |
| Name      [ nas                      ]           |
| User      [ optional                 ]           |
| Password  [                          ]           |
| [x] Remember password                            |
|                                                  |
| More options                                     |
|                          Cancel   [ Connect ]    |
+--------------------------------------------------+
```

- One address field accepts a URL, `user@host`, `\\server\share` or `s3://bucket`. The scheme sets the type; for http and https the app probes for copyparty, then WebDAV, 400 ms after typing stops. The type can always be set by hand. The first release with servers offers copyparty and SFTP, and the dialog lists other types once their protocols ship.
- Fields change with the type: key file and passphrase for SFTP, domain and share for SMB, encryption mode for FTP, endpoint, region, bucket and keys for S3 with provider presets.
- Connect tests the connection and opens the place. A failure keeps the dialog and puts the reason under the field it belongs to.
- Passwords are stored encrypted, with the key in the OS keychain. If there is no keychain, the "Remember" box says so and is off.
- An unknown host key or self-signed certificate shows the fingerprint and asks once. A changed one blocks the connection and says `The key for nas has changed since 3 March`, with "Review" as the focused button.

### Connection state

| State | Mark at the right of the place row | Status bar |
| --- | --- | --- |
| Not connected yet | none | none |
| Connecting | 12 px turning arc after 400 ms | `Connecting to nas` |
| Connected | 6 px filled dot, `text.muted` | `nas: connected` |
| Slow, no reply in 5 s | hollow dot | `Waiting for nas, 8 s` and Cancel |
| Offline | struck cloud icon | `nas: offline, retrying in 20 s` and Retry |
| Needs sign in | key icon, accent | `nas: sign in needed` |
| Certificate problem | warning icon, danger | `nas: certificate changed` |

Every state differs by shape as well as colour. Retries run at 2, 5, 10, 20 and then every 60 s, only while the place is on screen or has transfers.

### Listing and files

- A visited folder shows its last known listing at once with `Checked 2 h ago` in the status bar and updates in place. Additions made by the refresh wait behind a `4 new items` button when the user has scrolled or selected, so the grid never shifts under the pointer.
- An unvisited folder shows the header and sidebar at once and `Loading` text after 400 ms. No placeholder cells, because their number would be a guess.
- Thumbnails come from the disk cache, then the server's thumbnailer (copyparty), then an embedded preview through a range request, then the original if it is under 8 MB. Larger originals keep the type icon until opened. Visible cells go first and cells scrolled past are cancelled.
- Opening an uncached image from the grid starts the morph with the thumbnail at once. The server preview and then the original replace it as they arrive. Moving to an uncached item in the viewer shows its thumbnail at the final size at once. Each step swaps without a change of position. A step that arrives while the item is still moving blends over 80 ms, and later steps swap without a fade.
- A 2 px line at the bottom edge of the canvas shows real bytes fetched, after 400 ms. After 2 s, text joins it at the lower left: `12.4 of 48.1 MB, 6.2 MB/s`. With an unknown size only the text shows.
- Moving to another item cancels the fetch after 300 ms unless more than 80% has arrived.
- Fully cached files have a 12 px filled circle with a tick before the name, in remote folders only, at thumbnail size 128 and up. A pinned "Keep offline" file or folder uses a pin icon. Files without a mark have to be fetched.
- Offline, cached files open normally. Other names turn to `text.muted`, and opening one says `This file is on nas, which is offline`.
- Transfers appear as text in the status bar, for example `2 transfers  48%`. A click opens a panel 360 wide with one row per file: name, from and to, bytes, pause, cancel. Failed rows stay until retried or dismissed.

## 8. Keyboard map

Commands belong to contexts. The most specific context wins: tool, compare, 3D, 360, video and audio, image, viewer, browser, everywhere. Letters are matched by the character typed. Number row keys are matched by physical position, so they work on layouts such as French.

### Everywhere

| Key | Command |
| --- | --- |
| Ctrl+K, Ctrl+Shift+P | Command palette |
| F1, ? | Keys for the current context |
| Ctrl+O | Open file |
| Ctrl+G | Go to place or folder |
| Ctrl+N | New window |
| Ctrl+W | Close window |
| Ctrl+Q | Quit |
| Ctrl+, and F12 | Settings (F12 as in FastStone) |
| F6, Shift+F6 | Next, previous region (grid, sidebar, panels, controller) |
| Shift+F10, Menu | Context menu |
| Ctrl+Z, Ctrl+Y or Ctrl+Shift+Z | Undo, redo |
| Ctrl+Alt+Plus, Minus, 0 | UI scale up, down, reset |
| Media keys | Play, pause, next, previous |

### Viewer, every media type

| Key | Command |
| --- | --- |
| Page Down, Page Up | Next, previous item |
| Ctrl+Home, Ctrl+End | First, last item |
| Alt+Right, Alt+Left | Next, previous folder with media |
| Enter, F, F11 | Full screen |
| T | Browser at this item |
| Esc | Back one layer |
| I, Alt+Enter | Info panel |
| Shift+T, Shift+E, Shift+B | Filmstrip, tools, controller |
| N | Full screen status line |
| Delete | Move to trash. Shift+Delete deletes for good after a question. |
| F2 | Rename |
| F5 | Reload |
| F7, F8 | Move to, copy to |
| Q, \ | Tag, untag |
| Alt+1 to Alt+5, Alt+0 | Rate, clear rating |
| Ctrl+C, Ctrl+Shift+C | Copy file and picture, copy path |
| Ctrl+P | Print (phase 2) |
| Ctrl+Shift+R | Show in the system file manager |
| Shift+Enter | Open in the first external program |

### Image

| Key | Command |
| --- | --- |
| Space, Backspace | Next, previous |
| Right, Left | Next, previous when the image fits. Pan when it overflows. |
| Down, Up | Pan. Next, previous when the image fits. |
| Shift+arrows | Pan by a full window |
| Home, End | First, last item |
| Plus or =, Minus | Zoom in, out |
| Ctrl+0 | 100% (as in FastStone) |
| 1 to 6 | Fit modes (section 6) |
| Z | Switch between 100% and the last fit mode |
| Ctrl+Shift+L | Zoom lock |
| L, R | Rotate left, right |
| H, V | Flip horizontally, vertically |
| X | Crop |
| Ctrl+R | Resize |
| A | Adjust |
| C, M | Copy to, move to. The dialog takes 1 to 9 for recent folders; pressing C or M again repeats the last one. |
| S | Slideshow |
| B | Compare with next |
| G, comma, period | Pause animation, previous frame, next frame |
| Ctrl+Page Down, Ctrl+Page Up | Next, previous page |
| Ctrl+' | Pixel grid |
| Shift+K | Transparency background |
| Ctrl+S, Ctrl+Shift+S | Save, save as |

### Video and audio

These follow mpv, with exceptions listed after the table.

| Key | Command |
| --- | --- |
| Space, P | Play, pause |
| Right, Left | Seek 5 s |
| Up, Down | Seek 60 s |
| Shift+Right, Shift+Left | Seek 1 s, exact |
| Shift+Up, Shift+Down | Seek 5 s, exact |
| Home | Start of file |
| > and < | Next, previous item |
| Ctrl+Page Down, Ctrl+Page Up | Next, previous chapter |
| period, comma | Next, previous frame |
| [ and ] | Speed divided, multiplied by 1.1 |
| { and } | Half, double speed |
| Backspace | Normal speed |
| 9 and 0, / and * | Volume down, up |
| M | Mute |
| J, Shift+J | Next, previous subtitle track |
| V | Subtitles on, off |
| Z, X | Subtitle delay minus, plus 0.1 s |
| # | Next audio track |
| Ctrl+Plus, Ctrl+Minus | Audio delay plus, minus 0.1 s |
| L, Shift+L | A-B loop point, repeat off, file, folder |
| S | Save the current frame as an image |
| O | Show time and progress |
| Y | Lyrics (audio) |

Differences from mpv: Enter is full screen, Page Up and Page Down change item, Q tags, T opens the browser, 1 to 6 do fit modes. Enter and paging have to mean the same thing in a mixed folder.

### 3D and 360

| Key | Command |
| --- | --- |
| Arrows | Turn 15 degrees |
| Shift+arrows | Pan |
| Plus, Minus | Closer, farther |
| 1, 3, 7 | Front, right, top (also on the numeric pad, as in Blender) |
| Ctrl+1, Ctrl+3, Ctrl+7 | Back, left, bottom |
| 5 | Perspective or orthographic |
| period | Frame the picked part |
| Home | Frame all, reset |
| M | Shading mode |
| W | Wireframe |
| E | Next environment |
| G | Ground grid |
| U | Up axis |
| Space | Play, pause animation or video |
| P, Shift+P | Projection, stereo layout (360 and stereo files only) |

In 360 video, arrows turn the view and seeking uses Shift+Left and Shift+Right.

### Browser

| Key | Command |
| --- | --- |
| Arrows, Page keys, Home, End | Move in the grid |
| Enter | Open |
| Space | Look, and close it |
| Ctrl+Space | Add or remove from the selection |
| Backspace, Alt+Up | Parent folder |
| Alt+Left, Alt+Right | Back, forward |
| Ctrl+L | Edit the path as text |
| Ctrl+F | Filter |
| Ctrl+A, Ctrl+Shift+A | Select all, none |
| Ctrl+1, Ctrl+2 | Grid, list |
| Ctrl+Plus, Ctrl+Minus | Thumbnail size |
| Ctrl+B | Include subfolders |
| Ctrl+H | Hidden files |
| Ctrl+I | Preview pane |
| F9 | Sidebar |
| \ | Tag, untag |
| F2, F5, F7, F8, Delete | As in the viewer. F2 with several files opens batch rename (phase 2). |
| Ctrl+X, Ctrl+C, Ctrl+V | Cut, copy, paste files |
| Ctrl+Shift+N | New folder |

"Follow selection in new window" has no default key, since the obvious one, Ctrl+Shift+N, makes a folder in Windows Explorer.

### Rebinding and presets

- Settings, Keys lists every command with its context, keys and mouse bindings. It has a search field, and a "Press a key" button that finds the command for that key.
- A command can have several bindings, and mouse buttons and wheel directions can be bound like keys. A conflict in the same context names the other command and offers Replace or Cancel.
- Presets: FastMedia (default), FastStone, IrfanView, mpv. A preset changes only the bindings that differ. The user's own changes are stored on top in `keys.toml`, so switching a preset keeps them.
- The FastStone preset opens files from the browser in full screen and maps W to the system file manager. It also maps E to the external program. The IrfanView preset maps X to tag. The mpv preset restores mpv's Q, Enter, Page and digit keys for video.

### Command palette

The palette is 560 wide, 72 px from the top, with up to 10 rows of 32 px. Each row has the command name, its context when it differs from the current one, and its key at the right. An empty palette lists the 5 most recent commands, then those of the current media type. Commands that cannot run are listed with the reason, for example `Save: nothing changed`. Typing `/` searches folders and files in the current place, and `@` lists places. Matching is by word start, then subsequence. It opens within one frame and does no input or output on that path.

## 9. Mouse, trackpad and touch

| Input | Image | Video, audio | 3D | 360 | Browser |
| --- | --- | --- | --- | --- | --- |
| Wheel | Next, previous | Volume 2% | Zoom | Field of view | Scroll |
| Ctrl+wheel | Zoom at pointer | Zoom at pointer | Zoom | Field of view | Thumbnail size |
| Shift+wheel | Pan sideways | Seek 5 s | none | none | Scroll one page |
| Horizontal wheel | Pan sideways | Seek 5 s | none | Turn | none |
| Click | Nothing, closes menus | Nothing, shows controller | Nothing | Nothing | Select |
| Press and hold | 100% while held | none | none | none | none |
| Left drag | Pan when it overflows | Move the window | Orbit | Look | Select rectangle or drag files |
| Double click | Full screen | Full screen | Focus part | Full screen | Open |
| Right click | Menu | Menu | Menu | Menu | Menu |
| Right drag | none | none | Pan | none | none |
| Middle click | Browser | Browser | Browser | Browser | Open in viewer |
| Side buttons | Previous, next | Previous, next | Previous, next | Previous, next | Back, forward |
| Wheel over timeline | none | Seek 5 s | Step animation | Seek 5 s | none |

- A drag starts after 4 px of movement. Without it, a middle or right press is a click.
- In a window, a left drag on media that fits moves the window for video and does nothing for images, where press and hold owns the gesture. The title strip always moves the window.
- A single click has no function on an image because it would have to wait for the double click time before acting. `Z` does what a FastStone click does. "Click switches 100% and fit" is a setting, and it turns double click full screen off.
- Wheel through a mixed folder: when a wheel movement lands on a video, notches less than 400 ms apart keep moving to the next item. After a 400 ms pause the wheel controls the video's volume. The setting "Wheel changes item in every media type" removes the switch.
- The wheel moves one item per notch. High resolution wheels add up their movement to one full notch first, and at most one item changes per displayed frame.
- Trackpad: two finger scroll pans an overflowing image; on a fitted one, a horizontal swipe of 60 px moves one item. Pinch zooms at the pointer. A two finger swipe down or a pinch in below the fitted size closes the item, on systems that report gesture start and end. In 3D, two finger scroll orbits and pinch zooms. Known limit: pinch does not work on native Wayland until a later window library release. `Ctrl` + wheel zooms there.
- Touch: tap shows or hides the controller and the title strip, swipe changes item, pinch zooms, long press opens the menu. Swipe down closes a fitted item.
- Dragging a fitted image down with the mouse to close it is a setting, off by default, because press and hold owns that button. When it is on, a downward drag of 8 px before the 180 ms hold starts the movement. It is not offered for video, where a left drag moves the window.
- Menus and tooltips stay inside the window. Near an edge they shift to fit, and in a window too small for the context menu the menu scrolls.
- The pointer hides after 2000 ms without movement in full screen, and in a window only while video plays.
- Dropping files on a window opens them. Dropping on a folder or place copies them there. Known limit: native Wayland windows do not accept dropped files until a later window library release. Paste, Open and the command line work there.

## 10. States and messages

Messages name the file or place, say what happened, then offer one or two actions. State text is centred in the canvas, at most 420 wide: title at 18 px, one line at 14 px, buttons 16 px below. Moving to the next item works from every state.

| State | Text | Actions |
| --- | --- | --- |
| Empty folder | `This folder is empty` | New folder, Show hidden files (only if there are any) |
| No media, other files present | `No pictures, video, audio or 3D files here. 14 other files are hidden.` | Show all files |
| Filter without results | `Nothing matches "lisbon"` | Clear filter |
| Empty Library | `Open a folder to begin` | Open folder, Add a server |
| Unsupported file | `FastMedia can't open .psb files` with name and size | Open in another app, Show in file manager |
| Decode error | `This picture is damaged` and the decoder's reason in muted text. A partly decoded image is shown with a notice above it. | Try again, Copy details |
| Missing codec or GPU limit | `This GPU can't decode AV1 at 8K. Playing on the CPU.` | none, a notice |
| Huge image (over 100 MP, over 500 MB decoded, or a side above the GPU's texture limit) | Preview first, then tiles for the visible area. `Loading full detail` after 400 ms. When building the tiles would take over 10 minutes or exceed the tile cache, the reduced picture stays. | Load full detail, only in that last case |
| Too large for memory | `This picture needs 9.6 GB. 3.1 GB is free.` with the reduced version on screen | Load anyway |
| Permission denied | `You don't have permission to read Archive` and the owner when known | Try again |
| File gone | `DSC_0412.jpg was moved or deleted`. The item leaves the set on the next move. | Refresh folder |
| Network lost while viewing | The picture stays. Notice `Lost the connection to nas. Retrying.` | Retry now |
| Network lost while playing | Plays to the end of the buffer, holds the last frame, resumes there | Retry now, Stop |
| Disk full on save | `Not saved: 2.1 GB needed on F:, 0.4 GB free` | Save elsewhere |

Notices are 40 px high plates, 12 px above the controller zone, one at a time. They last 4 s, or 8 s with an action, and wait while hovered or focused. Errors that need a decision stay until dismissed.

Loading marks appear only after 400 ms. There is no spinner over the media.

## 11. Visual system

### Colour

All surfaces are exact greys (equal red, green and blue). Any tint beside a photograph changes how its colours are judged, which is why the usual blue-grey dark theme is ruled out. The accent is used for the chosen item, focus, the played part of a timeline and the one primary button in a dialog.

| Token | Dark | Light | Use |
| --- | --- | --- | --- |
| `canvas` | `#181818` | `#E6E6E6` | Behind media in a window |
| `canvas.full` | `#000000` | `#000000` | Behind media in full screen |
| `window` | `#202020` | `#F2F2F2` | Browser background, header |
| `panel` | `#262626` | `#EAEAEA` | Sidebar, pinned panels, status bar |
| `raised` | `#2E2E2E` | `#FAFAFA` | Menus, dialogs, fields |
| `hover` | `#363636` | `#DEDEDE` | Row and button hover |
| `pressed` | `#404040` | `#D0D0D0` | Pressed, selected row |
| `line` | `#3A3A3A` | `#CFCFCF` | Separators, unplayed timeline |
| `line.strong` | `#808080` | `#737373` | Field and checkbox borders, focus without selection |
| `text` | `#EDEDED` | `#1A1A1A` | Primary text and icons |
| `text.secondary` | `#B8B8B8` | `#474747` | Labels, supporting text |
| `text.muted` | `#A0A0A0` | `#555555` | Hints, muted names |
| `accent` | `#F0B429` | `#6E4A00` | Outline, focus ring, links, played timeline |
| `accent.fill` | `#F0B429` | `#F0B429` | Primary button |
| `accent.fill.hover` | `#F7C654` | `#F7C654` | |
| `accent.fill.pressed` | `#D99C12` | `#D99C12` | |
| `on.accent` | `#1A1A1A` | `#1A1A1A` | Text on the fill |
| `danger` | `#FF8A7A` | `#A3201A` | Error text and icons |
| `danger.fill` | `#B3261E` | `#B3261E` | Destructive button, with white text |
| `ok` | `#7CCB98` | `#1B5E35` | Finished transfer |
| `overlay` | `#141414` at 92% | same | Unpinned panels and plates over media |
| `overlay.text` | `#EDEDED` | same | Text on overlays |
| `scrim` | `#000000` at 40% | same | Behind dialogs |

Overlays are dark in both themes, because they sit on arbitrary pictures. A 92% solid plate over a pure white image is `#272727`, which leaves 12.8:1 for primary and 5.7:1 for muted text, with no blur pass. Text, icons and accents on an overlay use the dark column in both themes.

Computed contrast ratios: primary text is at least 8.8:1 on every surface in both themes. Secondary text is at least 5.2:1. Muted text is at least 4.6:1 on every surface except dark `pressed` (4.0:1), so selected rows use secondary text or stronger. `line.strong` is at least 3.0:1 on every surface except dark `pressed` (2.6:1), so it is not drawn there. Text on the accent fill is at least 7.2:1.

The canvas can be set apart from the theme: Theme, Black `#000000`, Dark `#181818`, Mid grey `#777777`, Light `#E6E6E6`, White `#FFFFFF`. `Ctrl+Shift+B` cycles them. Mid grey is for judging exposure.

The theme follows the OS on first run, with dark as the choice when the OS gives none. Reason for dark: a bright surround makes shadow detail harder to see, and most viewing here is on a screen in a dim room.

File kinds have no colours of their own, unlike Wharf. Thumbnails already carry the colour, and in lists the icon shape tells the kind.

A high contrast theme uses black, white, `#C8C8C8` and `#FFD24A`, 2 px lines and opaque overlays. It turns on with the OS setting.

### Type

The interface font is Source Sans 3 (SIL Open Font License), in weights 400 and 600. Reasons: its default digits all have the same width (checked in the font file, 472 units each), so counters and timecodes stay still without OpenType feature support in the toolkit. It is also narrow, which leaves more of a file name visible. Inter was rejected because its default digits vary in width, and IBM Plex Sans because its digits, though equal, are 27% wider.

Ship the two static files from Adobe's release unmodified, because subsetting a font with a reserved name can require renaming it. Source Sans 3 covers Latin, Greek and Cyrillic, including Vietnamese. Hebrew, Arabic, Devanagari, Chinese, Japanese, Korean and emoji in file names fall back to system fonts. Known limit: a line that mixes left to right and right to left text can show its parts in the wrong order, because the toolkit's bidirectional text is incomplete.

| Style | Size / line | Weight | Use |
| --- | --- | --- | --- |
| `title` | 20 / 28 | 600 | Dialog titles, audio track title, Library headings |
| `state` | 18 / 24 | 600 | Empty and error titles |
| `body` | 14 / 20 | 400 | Menus, settings, fields, info values |
| `body.strong` | 14 / 20 | 600 | Selected names, buttons |
| `small` | 13 / 18 | 400 | Grid names, info labels, title strip |
| `figure` | 12 / 16 | 400 | Counters, times, sizes, status bar |

Nothing is smaller than 12 px. No upper case labels and no letter spacing. Sizes use one decimal (`11.8 MB`), dates use the OS format, and time is `m:ss` or `h:mm:ss`. Text uses `x` between dimensions.

### Spacing and size

The scale is 2, 4, 8, 12, 16, 24, 32, 48. Inside a group use 4 or 8, between groups 16, around a page 16, around a dialog 24.

| Element | Height |
| --- | --- |
| Row in a tree, list or menu | 28 |
| Palette and settings control row | 32 |
| Button, text field | 32 |
| Icon button | 32 x 32, 28 x 28 in the title strip |
| Play button | 40 x 40 |
| Touch density setting | Rows and buttons grow to 44 |

### Icons

Phosphor, regular weight, MIT licence. It is available as a TTF, so icons draw through the text path and need no SVG renderer. Its set covers media, storage, network and 3D. Use 16 px in rows and 20 px in buttons, in `text.secondary`, with `text` on hover. The fill weight is used only for on states: play, pinned, cached, star. Do not mix in other sets. Protocols get a generic drive, cloud or bucket icon with the protocol written as text.

App icon: a dark frame with a yellow hand-drawn pencil line round it. It has to read at 16 px, where only the frame and one stroke remain.

### Shape and elevation

| Element | Radius |
| --- | --- |
| Media, thumbnails in the filmstrip and grid | 0 |
| Album covers | 2 |
| Buttons, fields, selected rows | 4 |
| Controller, menus, notices, dialogs | 8 |
| Edge panels | 0 |

Images are never rounded, because rounding removes pixels. Corners also stay square while an item moves between the grid and the viewer.

Level 0 is canvas, window and panel, told apart by tone. Level 1 is anything floating: menus, dialogs, the controller and notices. It has a shadow of 0 8 24 `#000000` at 32% and a 1 px `line` border. Edge panels have neither, because they are attached to the edge. There are no other levels.

### Focus

The keyboard focus ring is 2 px, `accent`, 2 px outside the control with square corners following the control's radius. On the accent button it is `text` instead of accent. On overlays it is `#F0B429` in both themes. The ring shows after keyboard input and hides after pointer input. In the grid, the selection outline also shows focus, and an unselected focused item has a 1 px `line.strong` outline. Media never gets a ring.

## 12. Motion

Motion shows where an item came from and where it went. It never delays input: the new state is active on the first frame, and every movement can be interrupted, reversed or skipped. Spring values are given as response in seconds and damping ratio. Values live in one file.

| What | Duration | Easing |
| --- | --- | --- |
| Hover, press, toggle, selection | 0 | none |
| Item to item in the viewer | 0 | none |
| Browser to viewer, Look | Spring 0.28 | damping 1.0 |
| Viewer to browser | Spring 0.24 | damping 1.0 |
| Viewer to browser without a place to return to | 120 ms, scale to 0.94 with a fade | ease out |
| Entering and leaving full screen | 0 (the OS may animate its own window) | none |
| Thumbnail to full picture, video or 3D view while moving | 80 ms blend | linear |
| Release after dragging an item away | Spring 0.30, starts at the pointer's speed | damping 0.85 |
| Fit mode change, 100% toggle | Spring 0.18 | damping 1.0 |
| Wheel or key zoom step | 95% in 120 ms, retargets at once | exponential |
| Hold for 100% | 0 | none |
| Media refit after pinning a panel | Spring 0.22 | damping 1.0 |
| Enter and leave compare | Spring 0.24 | damping 1.0 |
| Keyboard pan while a key is held | Constant 1200 px/s from the first frame | linear |
| Controller and pointer show | 0 | none |
| Controller hide | 120 ms fade | linear |
| Edge panel in | Spring 0.18, slides 16 px with a fade | damping 1.0 |
| Edge panel out | 100 ms fade, slides 8 px | ease out |
| Menu, palette, dialog | 0 in, 80 ms fade out | linear |
| Notice in and out | 120 ms fade | linear |
| Tree branch open | 0 | none |
| Reordering by drag | Spring 0.18 | damping 1.0 |
| 3D preset views and focus | Spring 0.30 | damping 1.0 |
| Orbit, pan, scrub, slider | Follows the pointer directly, no smoothing or inertia | none |
| Smooth wheel scroll in grid and lists | 100 ms to target, retargets at once | ease out |

Never animated: the change from one item to the next, thumbnails arriving, list changes after a refresh, counters, scrubbing, anything on launch. Movement after a click or key does not overshoot. Movement after a throw may overshoot slightly. A movement that is reversed or redirected continues from its current place and speed.

Opening morph: the thumbnail itself moves from its place in the grid to the fitted place in the viewer, above both. The grid fades to the canvas colour behind it. Larger versions of the picture replace the thumbnail as they arrive, and the movement never waits for them. Next, previous or any other command during the movement takes effect at once.

Closing runs the same movement in reverse, from the current zoom and position to the item's place in the grid. Images, video, album covers and 3D views all take part. A file opened from the OS has no thumbnail to grow from, so it appears in place.

A crossfade between images exists only as a slideshow setting (off, 200, 400 or 800 ms).

With reduced motion set in the OS, items open and close with an 80 ms fade and no movement. Zoom, fit, panel and 3D view changes are immediate, other fades take 80 ms, and smooth scrolling is off. 3D animation and animated images start paused. Direct dragging still follows the pointer. The app's own motion setting can override the OS, and its "off" value removes the fades too.

### Latency targets

| Action | Target |
| --- | --- |
| Input to a visible change | Next displayed frame, 16 ms at 60 Hz |
| Next image, already decoded | Next displayed frame |
| Next image, not decoded, 24 MP JPEG on SSD | Preview in 50 ms, full in 200 ms |
| Warm start from a double click, 24 MP JPEG | Full in 150 ms |
| Cold start from a double click, 24 MP JPEG | Preview in 250 ms, full in 400 ms |
| Second file while running | First pixels in 80 ms |
| Open or close, first movement | Next displayed frame |
| Browser usable after closing starts | Next displayed frame, with cached thumbnails |
| Opening morph | No missed frame in 95% of openings on the reference machine at 120 Hz |
| Folder of 10,000 local files | Names in 200 ms, scrolling without dropped frames |

"Full" in this table means sharp at the window's size. The build should measure these from the first version. The reference machine still has to be chosen.

## 13. Settings, first run, accessibility

### Settings

Settings open in the window as a page 720 wide with a 200 px section list. Changes apply at once, except the GPU choice and HDR output, which apply at the next start and say so. There is no Apply button. A changed row has a reset icon. A search field covers all sections. Settings are stored in `settings.toml`, which can be edited by hand and is reloaded on save. Key bindings are in `keys.toml`, and connections are in the local catalogue.

| Section | Main settings |
| --- | --- |
| General | Language, start page, open files in same or new window, history on or off, default app, GPU (automatic, power saving, high performance) |
| Appearance | Theme, canvas colour, UI scale 75% to 200%, density, title strip, motion (follow the system, on, reduced, off), animation speed 0.5x to 2x, morph when opening with a key (on by default) |
| Viewer | Default fit, wheel, click behaviour, edge panels, status line, wrap at end, resize window to image, preload count, drag down with the mouse to close (off by default) |
| Image | Smoothing, colour management, HDR output, pixel grid, animation autoplay, JPEG quality on save, backup before overwrite |
| Video and audio | Hardware decoding, resume, play next, subtitle language and look, output device, preview thumbnails for remote files |
| 3D | Default environment, shading, up axis per format, invert orbit |
| Browser | Thumbnail size, names, hidden files, folders first, confirm delete |
| Places | Connections, certificates and host keys, retry |
| Storage | Thumbnail cache (default limit 1 GB), remote file cache (default 5 GB), location, clear |
| Keys and mouse | Preset, bindings, import, export |
| About | Version, licences, check for updates (off by default) |

### First run

There is no wizard, account or import. A file opened from the OS is shown at once. After it is drawn, one notice appears a single time: `Move to an edge for panels. Right click for all commands.` It leaves after 8 s or on the first key.

Started from its icon, the app opens the empty Library with "Open folder" and "Add a server", the places tree filled with the user's own folders, and one row "Use the keys of: FastMedia, FastStone, IrfanView, mpv". The row goes away once answered or closed.

After the fifth file opened from the OS, Library shows one row, "Make FastMedia the default viewer". On Windows it opens the system's default apps page, since an app cannot set this itself. It does not return once closed. The app never registers itself for autostart.

### Accessibility

- All functions work from the keyboard. F6 reaches every region, including overlays, which then stay open until focus leaves.
- The accessibility tree uses the platform APIs. The grid is a list box with item count and position: `DSC_0412.jpg, picture, 14 March 2025, 37 of 412, tagged`. The canvas is an image with the file name, size and embedded description. Sliders announce time or percent.
- Item changes and states are announced politely, and errors at once; counters and playback time are not announced. Repeated item changes announce only the last after 300 ms.
- Icon buttons have a name and a tooltip with the key. Tooltips show after 500 ms, or at once on focus.
- Text contrast is at least 4.5:1 and control boundaries at least 3:1 (section 11). No state relies on colour alone.
- UI scale runs from 75% to 200% on top of the OS scale. At 200% the browser drops to the narrow layout instead of cutting labels.
- Targets are at least 24 x 24, or 44 with touch density.
- Hover panels have a key, and drag actions have a menu or key equivalent. The hold gesture has `Z`.
- Subtitles keep the user's own size, colour and background when set in settings.
- Known limit: there is no mirrored layout yet. Arabic and Hebrew translations wait until the toolkit handles bidirectional text. The browser and dialogs will then be mirrored, while timelines and media stay left to right.

## 14. What the design needs from the toolkit

The toolkit is egui 0.38 through `egui-winit` and `egui-wgpu`, without `eframe`. FastMedia runs its own window loop, draws media and grid pictures itself, and presents each frame. The list covers what the design needs from egui, the window library and the app's own layer together.

1. A custom GPU canvas inside the UI that shares its device and textures with the widgets, for images, video frames and 3D, with UI composited on top in the same frame.
2. Drawing on demand, with zero frames while idle, and display-synced drawing during playback.
3. App-drawn title strip with native snap, resize and window menu on Windows, inset traffic lights on macOS, and both decoration models on Linux.
4. Several windows in one process, monitors with different scales, and physical pixel placement for 100% zoom.
5. Raw input: side buttons, high resolution wheel deltas, pinch, press and release times, drag thresholds, pointer hiding, physical and character key codes. Pinch is missing on native Wayland for now.
6. File drag out to and in from the OS, native file dialogs, clipboard with files and images. For now, drag out is missing on Linux and drop is missing on native Wayland.
7. An accessibility tree on all three systems (AccessKit or equal), with custom nodes for the canvas and the virtual grid.
8. Virtual grids and lists of at least 100,000 items, with incremental thumbnail upload.
9. Font fallback to system fonts, middle truncation, input methods for text fields, right to left text. Lines with mixed direction and mirrored layout are not supported yet.
10. Colour managed output, with an HDR surface on Windows and macOS as a later step, and on Linux after that.
11. Exact control over borders, radii, one shadow and focus rings, and focus order across overlays. Menus and tooltips are drawn inside the window.
12. Overlay layer above the browser and below the viewer controls, frame callback with predicted display time, same texture handles in cells, flight and canvas.

The design needs no blur, no web view, no SVG at run time and no OpenType feature switches.

## 15. Build order for the MVP

Each step is usable before the next starts. `docs/architecture/03-app-shell-and-plan.md` holds the milestones and decides where the two orders differ.

1. Tokens, fonts, icon font, UI scale, light and dark.
2. Window shell with the title strip on each OS, first frame timing, single process with file handover.
3. Image canvas: fit modes, zoom, pan, hold for 100%, colour profiles, orientation.
4. Command registry with contexts and bindings. Every later component registers commands here, so the menu, palette and rebinding come from one list.
5. Folder set, previous and next, preload, counter, states for errors.
6. Full screen and status line.
7. Context menu, notices, tooltips, buttons.
8. Controller shell with the image controls.
9. Edge panel component with pinning, then the info panel.
10. Thumbnail service and filmstrip.
11. Virtual grid, header, path bar, sort, filter, selection, status bar.
12. Places sidebar with the local tree, then list view and Look.
13. Opening and closing morph between the grid, list, filmstrip and canvas.
14. File actions: copy, move, rename, trash, undo, tag.
15. Command palette, the key list (F1), settings page and key presets.
16. Video canvas, timeline, volume, tracks, speed, scrub preview.
17. Audio view, queue and the browser audio bar.
18. Add a place dialog, connection states, remote listing, fetch line, cache marks. Start with one protocol.
19. 3D canvas: orbit, shading, environments, animation, stats.
20. Library with Continue, pinned and recent.
21. Rotate, flip, crop, resize, save.

After the MVP: compare, adjust, waveform, 360 and stereo, slideshow options, transfers panel, keep offline, second window that follows the selection, batch rename, print, ratings filter, HDR output.

## 16. Open decisions

1. Whether compare should come earlier than the build plan has it, which is after 1.0. FastStone users will look for it; it is placed late because it needs a finished image canvas and nothing depends on it.
2. Whether edits to a remote file save back to the server or only as a local copy.
3. The reference machine for the latency targets.

## Sources

- FastStone Image Viewer, features and change log: https://www.faststone.org/FSViewerDetail.htm
- IrfanView keys: https://defkey.com/irfanview-shortcuts and https://www.irfanview.com/faq.htm
- qView: https://interversehq.com/qview/
- mpv default keys: https://github.com/mpv-player/mpv/blob/master/etc/input.conf
- mpv on-screen controller: https://github.com/mpv-player/mpv/blob/master/DOCS/man/osc.rst
- IINA defaults: https://github.com/iina/iina/blob/develop/iina/Preference.swift
- VLC keys: https://vlc-user-documentation.readthedocs.io/en/latest/userguide/hotkeys.html
- model-viewer controls: https://github.com/google/model-viewer/blob/master/packages/model-viewer/src/three-components/SmoothControls.ts
- Sketchfab Model Inspector: https://sketchfab.com/blogs/community/inspect-models-and-textures-like-never-before/
- Quick Look: https://support.apple.com/guide/mac-help/mh14119/mac
- Source Sans 3: https://github.com/google/fonts/tree/main/ofl/sourcesans3
- Phosphor icons: https://github.com/phosphor-icons/web
