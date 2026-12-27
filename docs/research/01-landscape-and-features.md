# Competitive landscape and feature set

Research date: 2026-12-27. Star counts and issue vote counts were read from the GitHub and GitLab APIs on that day.

How to read this file:

- "Unverified" means no source was found, or the claim rests on general knowledge of the program.
- Speed figures published by a project about itself are marked "self-reported". None of them were reproduced here.
- Reddit blocked automated reading, so user opinion comes from Hacker News, issue trackers and product forums. Reddit sentiment is a gap.

## 1. Main findings

1. The most common speed failure is listing the folder before showing the image. qView 5.0, qimgv and ImageGlass all shipped this bug. qView users measured 21 s to open an image in a 14,000 file folder (https://github.com/jurplel/qView/issues/476). qimgv changed the order to image first, listing second, and a 150,000 file folder went from 3-4 s to no delay (https://github.com/easymodo/qimgv/issues/383).
2. A combined image, video, 3D and remote viewer already exists. EyeCanSee (Rust, GPL-3.0, created 2026-10-21, 23 stars) covers photos, video, 3D, CAD, PDF, SFTP and FTP on Linux and Windows (https://github.com/IoSonoPiero/eyecansee). Breadth alone will not set FastMedia apart. See section 3.
3. ImageGlass 10 (August 2026) now runs on Windows, macOS and Linux, with ahead-of-time compilation and capped preloading (https://imageglass.org/news/introducing-imageglass-10-rebuilt-for-speed-and-cross-platform-support-107). It is the strongest general open source competitor for still images.
4. The target for speed is concrete. In the best public benchmark found, a warm start to a recognizable image takes about 125 ms in towavue, 174 ms in IrfanView and 612 ms in Windows Photos (https://github.com/sheetau/towavue/blob/main/docs/BENCHMARKS.md, self-reported by towavue).
5. Following the file manager's sort order is requested in several places: nomacs, Loupe, PicView and the qimgv discussion on Hacker News. ImageGlass and towavue advertise it.
6. Remote and network folders are handled badly by most viewers. Even mounted shares cause stalls because programs open every file to read its header.

## 2. Established image viewers

### FastStone Image Viewer (Windows, closed source, free for personal and educational use)

Version 8.5, 2026-06-24. Source for the whole section unless noted: https://www.faststone.org/FSViewerDetail.htm

- Does well: folder browser plus full screen viewer. In full screen, panels for EXIF, thumbnails and tools appear when the mouse touches a screen edge.
- One-click magnifier, one-click switch between best fit and actual size, compare up to 4 images, batch convert and rename, clone stamp, healing brush, curves, levels, 150+ slideshow transitions, contact sheets, scanner import, screen capture, portable version.
- Recent additions show where demand went: AVIF (7.8), native WebP read and write (8.1), JPEG XL and PDF (8.4), SVG (8.5).
- HEIC depends on Windows codecs. Video may need third-party codecs on older Windows.
- Users like drag to reorder, batch rename and adjustable thumbnail sizes (https://hn.svelte.dev/item/40559657). One user says large JPEGs show virtually instantly from a cold start (https://news.ycombinator.com/item?id=39887241).
- Missing: Linux and macOS versions. A Fedora user asking for the closest match was pointed to XnView MP, digiKam, gThumb, Geeqie and nomacs, and nothing was called a full replacement (https://discussion.fedoraproject.org/t/the-image-viewer-closest-to-faststone-image-viewer-on-linux/206718).
- HDR display and colour management quality: unverified.

### IrfanView (Windows, closed source, free for non-commercial use)

- Does well: speed, format plugins, lossless JPEG rotate and crop (also in batch), multithreaded batch conversion, watermark, IPTC editing, command line options, one EXE and no registry changes without permission (https://www.irfanview.com/main_what_is_engl.htm).
- Users love paste, crop, save as a quick workflow, and holding the arrow key to flip through an image sequence (https://news.ycombinator.com/item?id=39874931).
- Complaints: dated look, a dialog that interrupts at the end of a folder, weak multi-monitor behaviour, stopping on files that are not images, Windows only (same thread).
- The dialog at the end of a folder is a useful negative example. Show a short on-screen hint instead.

### XnView MP (Windows, macOS, Linux, closed source, free for private use)

- 500+ formats read, about 70 written, persistent thumbnail cache, filmstrip, compare up to 4, batch rename and convert, metadata editing, portable build (https://www.xnview.com/en/image-viewer/). Commercial licence from 29 EUR (https://www.xnview.com/en/xnview-mp/).
- Complaint: the interface freezes on cloud folders because the program opens every file to detect its type, which makes Windows download the whole folder. The author answered that labels need the file header (https://newsgroup.xnview.com/viewtopic.php?p=207224).
- It can upload by FTP since 0.30 (https://newsgroup.xnview.com/viewtopic.php?p=85673). Browsing remote servers was not found.

### nomacs (Windows, Linux, GPL-3.0, 3,463 stars)

- Does well: synchronised pan and zoom across several windows for comparison, RAW and PSD, basic editing (https://nomacs.org/).
- Top open requests: always on top in frameless mode (#607), recursive folder scan (#297), better colour management (#459), Explorer sort order (#1101), star rating filter (#138), HDR and high bit formats (#285), and keeping position as well as zoom (#556, now closed). Tracker: https://github.com/nomacs/nomacs/issues
- Maintenance risk is visible. Its most voted issue is "Status of nomacs project" (#612) and #987 asks for volunteers.

### qView (Windows, macOS, Linux, GPL-3.0, 3,858 stars)

- Does well: almost no interface.
- Version 5.0 lost speed on big folders. Users reported 5,000 files: 3.5 s to open and 6 s per switch. 14,000 files: 21 s and 44 s (https://github.com/jurplel/qView/issues/476).
- Requests: mouse wheel to browse (#707), on-screen next and previous buttons (#833), sharp pixels when zoomed in (#356), single instance (#823), comic reading (#64), HDR (#214). Tracker: https://github.com/jurplel/qView/issues

### ImageGlass (Windows, macOS, Linux, 15,484 stars)

- Version 10 is a rewrite on .NET with Avalonia, compiled ahead of time. It decodes off the UI thread and pre-decodes neighbours with limits on memory, file size and pixel dimensions. Settings are searchable. Codecs are plugins (https://imageglass.org/news/introducing-imageglass-10-rebuilt-for-speed-and-cross-platform-support-107).
- Classic is GPLv3. A paid Pro edition holds the live HDR tone mapping controls (same source).
- Limits: macOS needs Apple Silicon, Linux build is X11 x64, and several features work on Windows only (same source).
- 10.1 cut average colour and tone mapping time from 84 ms to 13 ms, and the slowest HDR photo from 946 ms to 54 ms. It also reports faster opening on SMB shares (https://imageglass.org/news/announcing-imageglass-10-1-6x-faster-photo-processing-new-printing-and-projector-tool-115, self-reported).
- History worth learning from: years of "slow launch" reports (#794, #1832), traced to .NET start-up and to listing the folder first. Version 9 added a "Startup Boost" that keeps the program preloaded. Users disagreed on whether a photo viewer should do that.
- Requests: images inside archives (#254, 16 votes), star or flag marking (#141, 13 votes), minimal video support in mixed folders (#898, 9 votes, open). Tracker: https://github.com/d2phap/ImageGlass/issues
- Trust can be lost fast: a 2022 Hacker News thread about a bundled dependency accused of being malware had 214 points (https://news.ycombinator.com/item?id=30037417).

### JPEGView, sylikc fork (Windows, 3,067 stars)

- Does well: small and very fast. Uses AVX2 or SSE2 and up to 4 cores, a high quality resampling filter, on-the-fly exposure and colour correction. The 64-bit installer is about 4 MB (https://github.com/sylikc/jpegview).
- For RAW files it opens the embedded JPEG by default (`DisplayFullSizeRAW=0`) (https://raw.githubusercontent.com/sylikc/jpegview/master/src/JPEGView/Config/JPEGView.ini).
- Users call it the fastest for flipping through folders (https://news.ycombinator.com/item?id=43165756).
- Missing: checkerboard for transparency (#43), theme following (#71). Settings live in an INI file, which some users dislike. Last push was 2024-08-09.

### Honeyview and BandiView (Windows, closed source)

- Honeyview is discontinued. Its appeal was speed and reading images inside ZIP, RAR, 7Z, CBR and CBZ without extracting (https://www.bandisoft.com/honeyview/).
- BandiView continues it. HDR output, HEIC and webtoon mode are in the paid edition, and the free edition is not listed as ad-free (https://www.bandisoft.com/bandiview/). HDR output behind a payment is an opening for a free program.

### qimgv (Windows, Linux, GPL-3.0, 3,191 stars)

- Does well: configurable keys, quick copy and move panel with folders on keys 1 to 9, scripts, optional video through libmpv (https://github.com/easymodo/qimgv).
- Its HN thread is mostly praise for speed and keyboard use. Complaints: 130 MB of DLLs on Windows, crashes on large video, no Explorer order, too little editing, region zoom is hard (https://hn.svelte.dev/item/40559657).
- Requests: recursive viewing (#252, #393), always visible thumbnail strip (#66), archives (#185), search and filter bar (#558), random order (#398), keep zoom and position (#446). The most voted issue asks whether it is still maintained (#661, 19 votes). Tracker: https://github.com/easymodo/qimgv/issues

### Geeqie, gThumb, feh, imv, swayimg, Loupe (mostly Linux)

- Geeqie (643 stars) uses two pass rendering: a fast nearest-neighbour pass on screen first, then the high quality scale and ICC correction. Its manual warns that colours may visibly change in the second pass (https://www.geeqie.org/help/GuideOptionsImage.html). FastMedia should apply colour conversion in the first pass.
- gThumb: the top open request, with 25 votes, is moving between images with the arrow keys (https://gitlab.gnome.org/GNOME/gthumb/-/issues/12).
- feh is praised for speed and disliked for its default bindings (https://hn.svelte.dev/item/40559657). It can reload when the file changes and open remote files through libcurl (https://man.archlinux.org/man/feh.1.en).
- imv moved from GitHub to sr.ht (https://github.com/eXeC64/imv). swayimg is active; users asked for GPU rendering and touch (https://github.com/artemsen/swayimg/issues).
- Loupe is GNOME's viewer, in Rust. Decoders run in sandboxed processes through glycin, so a decoder crash does not end the viewer (https://blogs.gnome.org/sophieh/?p=759).
- Loupe requests: basic editing (#3, 41 votes, closed), disable slide animation (#303, #245), rename (#128), file manager sort order (#2), startup slower than Eye of GNOME (#247). One user timed Loupe 45 at 0.87-1.10 s against 0.76-1.04 s for Eye of GNOME in a virtual machine (https://gitlab.gnome.org/GNOME/loupe/-/issues/247). The times come from the `time` command and probably include closing the window, so treat them as weak evidence.

### Apple Preview and Quick Look (macOS)

- Quick Look's strength is the space bar plus arrow keys. One user describes flipping through dozens of documents in barely more time than the key takes to move (https://news.ycombinator.com/item?id=28134000).
- Preview and Quick Look show ISO and Apple gain maps, AVIF and JXL in HDR since macOS 15 (https://gregbenzphotography.com/hdr-display-photo-software/).
- Users say Quick Look got worse at video, and ask IINA for a Quick Look plugin that hands over the playback position (https://github.com/iina/iina/issues/146).
- QuickLook for Windows copies the idea and has 26,509 stars (https://github.com/QL-Win/QuickLook), which shows the size of the demand on Windows.
- macOS users who miss IrfanView recommend Phoenix Slides: 897 KB download, precached slideshows, embedded previews used for thumbnails, recursive folders (https://blyt.net/phxslides/).

### Windows Photos

- Long record of complaints: slow start, blurry first frame, movement when the full image arrives (https://news.ycombinator.com/item?id=43977784, https://news.ycombinator.com/item?id=24201071).
- In 2024 Microsoft answered slower launches by starting Photos in the background at login (https://www.windowslatest.com/2024/06/28/microsofts-solution-to-run-photos-app-faster-on-windows-11-is-to-launch-it-at-startup).
- It is improving. Microsoft's October 2026 post claims a native viewer that opens photos up to 30% faster, better HDR and more file types, starting with Insiders (https://blogs.windows.com/windowsexperience/2026/10/15/meet-the-new-photos-app-on-windows-11/). "Faster than Photos" is a shrinking advantage.

### ACDSee, Eagle, PureRef

- ACDSee 2.x and 3.x are remembered for preloading the next image and for partial display while decoding (https://news.ycombinator.com/item?id=39884516, https://news.ycombinator.com/item?id=39882799). Users say it later became bloated. The current product is a paid RAW editor and asset manager (https://www.acdsee.com/en/products/photo-studio-ultimate/).
- Eagle is a paid asset manager with tags, smart folders and colour search, and claims 450,000+ users (https://eagle.cool/). It imports files into its own library (unverified). FastMedia should leave files where they are.
- PureRef is a reference board: free placement, always on top, paste and drag from the browser, notes, desaturate (https://www.pureref.com/). Always on top and paste to view are cheap to borrow.

### tev and QuickView (HDR)

- tev (1,473 stars, GPL-3.0) displays HDR on all three desktop systems, reads ICC and CICP, and supports gain maps, histograms, false colour and error metrics (https://github.com/Tom94/tev). It is the best open reference for correct HDR. It targets graphics work more than family photos.
- QuickView (778 stars, GPL-3.0) is Windows only, uses Direct2D, tiles huge images and has a debug overlay on F12 with decode time, render time and memory (https://github.com/justnullname/QuickView). A built-in timing overlay is worth copying from the first build.

## 3. Rust viewers and direct competitors

- oculante (1,818 stars, MIT) supports many formats, channel inspection, non-destructive edits, lossless JPEG operations and stdin input. It is in maintenance mode until a rewrite is done (https://github.com/woelper/oculante). The rewrite was forced by its windowing framework, notan: builds failed on recent GNOME Wayland, Debian and Ubuntu (https://github.com/woelper/oculante/issues/746). Lesson for the architecture study: the choice of window and GPU layer can end a project.
- Emulsion (449 stars, MIT) is marked discontinued (https://github.com/ArturKovacs/emulsion).
- viu (3,332 stars, MIT) shows images in a terminal, so it is not a competitor (https://github.com/atanunq/viu).
- ViewSkater preloads 5 images ahead and behind plus a 1 GB cache of visited images. It is built for holding a key or dragging a slider through large sets (https://github.com/ggand0/viewskater-egui).
- ViewRS (319 stars one week after creation, MIT) uses GPUI and a 2048 px display proxy, with 2 neighbours preloaded and a 5 entry, 64 MB cache. No video, HEIC or RAW (https://github.com/pandaJS404/ViewRS). Its tracker already has a report of stutter on the first open in a large folder (#16) and requests for wheel browsing (#10), archives (#19) and rename (#8).
- SimpleImageViewer (85 stars, GPL-3.0) has HDR output, tiled gigapixel images and background music, on egui (https://github.com/z16166/SimpleImageViewer).
- NitroView (by the author of MPlayer, according to its HN post) uses its own decoders and claims a 24 MP JPEG in about 11 ms on a desktop Intel CPU, self-reported (https://github.com/gereoffy/jpeg-nitro, https://news.ycombinator.com/item?id=50589127).

Projects with nearly the same goal as FastMedia:

| Project | Covers | Gaps found |
|---|---|---|
| EyeCanSee (GPL-3.0, 23 stars) https://github.com/IoSonoPiero/eyecansee | Images, video, audio, 3D, CAD, PDF, SFTP, FTP, FTPS, Android phones, editor, conversion | No macOS build listed. No SMB, WebDAV or S3 listed. No speed figures. Saving a 10-bit or HDR HEIC loses HDR. HDR display: unverified |
| Specular (MIT, 4 stars, v0.1.6) https://github.com/amazynk/specular | 400+ formats, video, 3D, RAW development, culling, catalogue, three systems | Very wide scope. Network shares are mentioned; a code search for "sftp" and "webdav" found nothing |
| towavue (Apache-2.0, 51 stars) https://github.com/sheetau/towavue | Images, video, audio, trimming, tabs, Explorer order, published benchmarks | Windows 11 x64 only. No HDR tone mapping, no embedded ICC conversion. RAW is an open request (#12) |
| kinora (MPL-2.0, 10 stars) https://github.com/sudiptacmd/kinora | Video, audio, photos, synced watching, three systems and Android | Player first. Photo side is basic |
| bloom (GPL-3.0, 8 stars) https://github.com/fellery/bloom | Images, RAW, video, 26 effects, tiled textures | No 3D or remote access listed |

All five are small. Four were created after August 2026 (towavue, EyeCanSee, Specular, kinora). The field is moving, so publishing early matters.

## 4. Video and audio players

- mpv (38,801 stars) is the quality reference and has an embeddable library. Hardware decoding is off by default for reliability. Images are shown for 5 s unless `--image-display-duration=inf`. `--autocreate-playlist=same` builds a playlist from the folder. `--prefetch-playlist` only opens the next URL and only predicts forward (https://github.com/mpv-player/mpv/blob/master/DOCS/man/options.rst). So mpv alone does not give an instant previous image.
- Some people already use mpv for images, video and audio because the keys are the same, at the cost of scripts and configuration (https://news.ycombinator.com/item?id=40565404). A script pack for this has 370 stars (https://github.com/occivink/mpv-image-viewer). This is the clearest evidence that one app for all media is wanted.
- mpv's top issue is a request for an official GUI (#5500, 106 votes). Single instance mode is another (#4954, 27 votes). Seek bar thumbnails need a third-party script, thumbfast, with 1,808 stars (https://github.com/po5/thumbfast).
- VLC plays nearly everything without codec packs, uses zero-copy GPU decoding and reads network streams (https://www.videolan.org/vlc/features.html). Users ask for previous and next media in the same folder (https://code.videolan.org/videolan/vlc/-/issues/22382).
- MPC-HC (16,513 stars) offers seek bar preview, resume, A-B repeat, subtitle search, Page Up and Page Down for the next file in the folder, and rebindable keys with search. The maintainer says 90% of requests are for things it already does (https://github.com/clsid2/mpc-hc). A searchable command list solves this.
- MPC-BE is a GPL v3 fork of the same family for Windows (https://github.com/Aleksoid1978/MPC-BE). Differences from MPC-HC in daily use: unverified.
- IINA (47,718 stars) wraps mpv in a native macOS interface with trackpad gestures, picture in picture and plugins (https://iina.io/). Requests: AirPlay (530 votes), Chromecast (307), DLNA (110), bookmarks (51), Quick Look (41). Also SFTP (#289) and an FTP file browser (#2104). Tracker: https://github.com/iina/iina/issues
- Celluloid (1,503 stars) wraps mpv for GNOME. Requests: seek preview (#390), saved playlist (#594), resume (#822), a music mode (#439). Tracker: https://github.com/celluloid-player/celluloid/issues
- PotPlayer (Windows, closed source) is praised for step keys: subtitle sync, audio sync, A-B repeat and frame step on single keys (https://news.ycombinator.com/item?id=39882167). Some 2019 versions bundled third-party software with an opt-out (https://en.wikipedia.org/wiki/PotPlayer).
- F3D (5,237 stars, BSD-3-Clause) is the reference for quick 3D viewing. It opens glTF, USD, STL, STEP, PLY, OBJ, FBX and Alembic, makes thumbnails and has a C API (https://github.com/f3d-app/f3d). Users ask for more formats and measuring tools.

## 5. What makes a viewer feel fast

1. Show the requested file first, list the folder second. Queue next and previous key presses until the listing is ready (https://github.com/easymodo/qimgv/issues/156).
2. Avoid opening files during a listing. Use directory entries only. Check the cloud placeholder attribute before reading headers (https://newsgroup.xnview.com/viewtopic.php?p=207224).
3. Decode ahead in the direction of travel. Both ViewRS and ViewSkater preload neighbours in both directions, and ViewRS weights by direction.
4. Cap the cache by bytes. A 24 MP image is 96 MB as 8-bit RGBA, so 5 images on each side plus the current one is about 1 GB. A display-size copy cuts this: at 2048 px on the long side a 3:2 image is about 11 MB. Decode full resolution only for the current image, or on zoom.
5. Use the embedded preview for RAW files, then load the full data on demand (JPEGView default).
6. Keep geometry stable. Users notice when the image moves or changes colour as the full version replaces the preview (Windows Photos, Geeqie).
7. Tile images that exceed the GPU texture limit. This was the answer to a user with gigapixel PNGs (https://hn.svelte.dev/item/40559657).
8. Cancel decoding for images the user has already passed.
9. Load optional interface parts after the first image. qimgv gained 50-100 ms this way (https://github.com/easymodo/qimgv/issues/156).
10. Hand new files to the running process through single instance mode. Avoid a login service: ImageGlass users objected to one (https://github.com/d2phap/ImageGlass/issues/1832).
11. Cut transition animations by default. Loupe users asked to turn them off.

## 6. Hard numbers

| Measurement | Value | Source and conditions |
|---|---|---|
| Start to recognizable image | towavue 125 ms, IrfanView 174 ms, Photos 612 ms | towavue benchmark, 10 files, files already in the disk cache, Windows 11, self-reported |
| Next or previous image | towavue 28 ms, Photos 38 ms, IrfanView 77 ms | Same source, 800 x 650 window |
| Open file in a running app | towavue 38 ms, IrfanView 90 ms | Same source. Median capture call took 15 ms, so small gaps are uncertain |
| Video start | towavue 249 ms, VLC 473 ms, MPC-HC 871 ms | Same source |
| Video seek | towavue 86 ms, MPC-HC 91 ms, VLC 543 ms | Same source |
| Audio start | towavue 176 ms, VLC 251 ms, MPC-HC 438 ms | Same source |
| Window ready | ViewRS 124 ms, Photos 348 ms | ViewRS README, Ryzen 7 9700X, self-reported |
| Private memory, one small JPEG | ViewRS 30 MB, Photos 142 MB | Same source |
| Private memory, folder of 16 8 MP JPEGs | ViewRS 60 MB, Photos 187 MB | Same source |
| Launch to 24 MP JPEG | Specular 130 ms | Specular README, Linux laptop, headless session, self-reported |
| Peak memory, 200 MP JPEG panning | Specular 421 MB at 66 fps | Same source |
| 385 images, full screen, as fast as possible | QuickViewer 17 s, IrfanView 32 s, Photos 98 s | BetaNews, 2017. That is 44, 83 and 255 ms per image. https://www.betanews.com/2017/06/26/quickviewer-is-a-very-very-very-fast-image-viewer/ |
| Folder of 14,000 to 16,000 files, open one image | qView 5.0: 21 s | User measurements, https://github.com/jurplel/qView/issues/476 |
| Memory failure | ImageGlass: 39 GB on a 19 MB SVG | https://github.com/d2phap/ImageGlass/issues/2612 |

No independent, reproducible figures were found for FastStone, XnView MP, nomacs, JPEGView or qimgv. A public benchmark that includes them would be new and useful.

Proposed budgets for FastMedia (a judgement based on the table, to be tested on a mid-range SSD laptop):

- Warm start to a 24 MP JPEG on screen: under 150 ms. Cold start: under 400 ms.
- Next or previous when preloaded: one display frame, 16 ms at 60 Hz. When missed: under 100 ms for a 24 MP JPEG.
- Extra delay caused by a 100,000 file local folder: under 10 ms before the first image.
- Idle CPU on a still image: 0%.
- Memory: under 100 MB with one 24 MP image at screen size, plus a cache with a default cap of 512 MB.

## 7. Recurring user requests

| Request | Where it appears |
|---|---|
| Follow the file manager's sort order | nomacs #1101, Loupe #2, PicView #328, HN on qimgv |
| Browse subfolders as one list | nomacs #297, qimgv #252 and #393, gThumb #218 |
| Keep zoom and position between images | nomacs #556, qimgv #268 and #446, Loupe #460, swayimg #230, ImageGlass #795 |
| Mouse wheel choice: browse or zoom | qView #707, #833, #249, nomacs #237, ViewRS #10 |
| Images inside archives | ImageGlass #254, qimgv #185, ViewRS #19 |
| Star, flag or mark while viewing | ImageGlass #141, nomacs #138, swayimg #312 |
| Video in the same folder | ImageGlass #898, Geeqie #510 |
| Single instance | nomacs #67, qView #823, mpv #4954 |
| Sharp pixels at high zoom | qView #356, qimgv #37 |
| Delete to trash without a dialog | qView #210, qimgv #37 |
| Rename from the viewer | Loupe #128, ViewRS #8 |
| Linux build | ImageGlass #614, PicView #363, HN on IrfanView |
| HDR shown correctly | ImageGlass #956, #1488, #2362, qView #214, nomacs #285 |
| Colour management | nomacs #459, gThumb #231, HN on Electro |
| Fast on network folders | qimgv #383, ImageGlass #1291, #1568, #2306 |
| Seek bar preview and resume | Celluloid #390 and #822, thumbfast |

## 8. Feature inventory with priorities

MVP is the first public release. v1 is the first release that delivers the full pitch. "Later" means after v1. "Skip" means decline unless the goal changes.

### Browsing and navigation

| Feature | Priority | Reason |
|---|---|---|
| Open a file, show it before listing the folder | MVP | The main speed promise, and the bug competitors shipped |
| Next, previous, first, last by key, wheel and side buttons | MVP | Core action |
| Directional preloading with a byte cap | MVP | Needed for instant next |
| Natural name, date, size and type sorting | MVP | Basic expectation |
| Match Explorer sort order when opened from it (Windows) | v1 | Top request, but needs shell code per system |
| Match Finder, Nautilus and Dolphin order | Later | No common interface, and gains are smaller |
| Mixed folders: images, video and audio in one sequence | MVP | Main difference from most viewers |
| Watch the folder for changes | MVP | Deleted and new files otherwise break navigation |
| Quiet end-of-folder hint, optional loop | MVP | IrfanView's dialog is a known annoyance |
| Subfolders as one list | v1 | Frequent request, needs streaming listing |
| Jump to next or previous folder | v1 | Praised in IrfanView (https://news.ycombinator.com/item?id=39904927), added in ImageGlass 10.1 |
| Type to filter by name | v1 | Large folders are hard to use without it |
| Random order | v1 | Cheap once the sort code exists |
| Tabs | Later | Few requests found |
| Archives (ZIP, CBZ, then RAR and 7Z) | v1 | Frequent request, and it fits a virtual file system |
| Remote: SFTP | v1 | Part of the pitch, and few viewers have it |
| Remote: SMB without mounting, WebDAV | v1 | Common on home NAS boxes |
| Remote: S3 compatible, FTP and FTPS | Later | Smaller audience, same interface |
| Android phones over MTP | Later | Useful, but the protocol is slow and EyeCanSee already does it |
| DLNA browsing | Later | Requested in IINA, separate protocol work |

### Viewing and formats

| Feature | Priority | Reason |
|---|---|---|
| JPEG, PNG, WebP, GIF, BMP, TIFF, ICO, QOI | MVP | Everyday files |
| AVIF and JPEG XL | MVP | Asked for in the trackers of qView, JPEGView, nomacs, Loupe and viu |
| HEIC | MVP on systems with a decoder, else v1 | iPhone photos. Patent and licence terms need a decision |
| Animated GIF, WebP, APNG with pause and frame step | MVP | Expected, simple with the same timeline |
| SVG rendered again on zoom | v1 | Users dislike SVG scaled from a bitmap |
| RAW through the embedded preview | MVP | Cheap, and gives instant RAW browsing |
| RAW full decode | v1 | Slower, needs a RAW library |
| PSD merged image | v1 | Common for designers |
| EXR and Radiance HDR | v1 | Goes with the HDR pipeline |
| Images larger than GPU texture limits (tiles) | v1 | Needed for scans and panoramas. MVP shows a reduced copy |
| glTF, GLB, STL, OBJ, PLY with orbit controls | v1 | Core of the pitch, four parsers cover most files |
| FBX, USD, STEP | Later | Heavy libraries. F3D exists |
| Transparency checkerboard and background colour | MVP | Frequent small request |
| Multi-page TIFF | v1 | Office scans |
| PDF | Skip for now | Different product. FastStone added it, few viewer users asked |
| Motion Photos and Live Photos | Later | Good fit with the video engine |
| 360 degree panoramas | Later | Easy after the 3D view exists |
| Text recognition | Skip | Outside a fast viewer |

### Zoom and pan

| Feature | Priority | Reason |
|---|---|---|
| Zoom at the cursor, drag to pan | MVP | Core action |
| Fit, fill, fit width and 1:1, with one key between fit and 1:1 | MVP | Most used control in FastStone |
| 1:1 means physical pixels on scaled displays | MVP | Blurry otherwise |
| Keep zoom and position between images | MVP | Requested in five trackers |
| Nearest-neighbour above a chosen zoom | MVP | Pixel art and inspection |
| High quality downscaling | MVP | JPEGView is praised for it |
| Hold to magnify | v1 | Signature FastStone feature |
| Enlarge small images: on or off | MVP | Opinions differ, so offer a setting |
| Zoom to a dragged region | v1 | Mentioned as missing in qimgv |
| Trackpad pinch and touch | MVP for trackpad, v1 for touch | Expected on laptops |
| Transition animation | Later, off by default | Users ask to remove it |

### Compare

| Feature | Priority | Reason |
|---|---|---|
| Two images side by side, linked zoom and pan | v1 | The reason people pick nomacs and FastStone |
| Up to four images | v1 | FastStone and XnView MP both have it |
| Flicker between two images in place | v1 | Cheap and best for small differences |
| Difference view and metrics | Later | Niche, tev covers it |
| Compare two videos | Later | Needs two synced decoders |

### Slideshow

| Feature | Priority | Reason |
|---|---|---|
| Timed slideshow, loop, random | v1 | Expected, small work |
| Videos play to their end in the slideshow | v1 | Natural in a mixed app |
| Fade transition | Later | One is enough |
| Background music | Later | Low demand found |
| 150 transitions, export to video or EXE | Skip | High cost, dated |

### Metadata

| Feature | Priority | Reason |
|---|---|---|
| EXIF orientation applied | MVP | Images are wrong without it |
| Info panel: size, date, camera, lens, exposure | MVP | Expected |
| Media details: codec, bitrate, frame rate, channels | MVP | Same panel for video and audio |
| Histogram and pixel value | v1 | Photographers and developers |
| GPS with a link to a map, only on click | v1 | Common, no automatic network use |
| Star rating and label written as XMP | v1 | Culling request in three trackers |
| Strip metadata on export | v1 | Privacy, small work |
| Edit EXIF, IPTC, XMP | Later | Risk of damaging files |
| Generation prompt text in PNG | Later | Now present in BandiView and ViewRS, simple text view |

### Colour management and HDR

| Feature | Priority | Reason |
|---|---|---|
| Embedded ICC profile to monitor profile | MVP | Wrong colours are a bug, and retrofitting is painful |
| Update when the window changes monitor | v1 | Laptops with a second display |
| Tone map HDR to SDR screens | v1 | Dark HDR images are a repeated complaint |
| HDR output on Windows and macOS | v1 | Free programs rarely do it well |
| HDR output on Linux | Later | Depends on compositor support |
| Gain maps (Ultra HDR, Apple, ISO 21496-1) | v1 | Phones produce these by default (unverified share) |
| Clipping and exposure overlay | Later | tev and RAW tools cover it |

The internal pixel path should be floating point from the start, even while the MVP shows SDR only.

### Light editing, convert, rename

| Feature | Priority | Reason |
|---|---|---|
| Rotate and flip, lossless for JPEG | MVP | Most common fix |
| Crop | v1 | Requested in Loupe #409 and in the qimgv HN thread |
| Resize and save as | v1 | IrfanView's daily use |
| Brightness, contrast, exposure, white balance | v1 | Shader work, preview is instant |
| Undo, and never overwrite without asking | v1 | Trust |
| Batch convert and resize | v1 | FastStone and IrfanView users rely on it |
| Batch rename with preview and undo | v1 | Named as a favourite FastStone feature |
| Arrows, text, blur over private data | Later | Loupe #446 has 10 votes |
| Trim video without re-encoding, save frame | Save frame v1, trim later | Frame export is trivial |
| Healing, layers, RAW development, generative edits | Skip | Editor territory |

### File actions

| Feature | Priority | Reason |
|---|---|---|
| Delete to trash with undo, no dialog | MVP | Repeated request |
| Rename in place | MVP | Repeated request |
| Copy file, copy image, copy path, show in folder, open with | MVP | Small, used daily |
| Copy or move to folders on keys 1-9 | v1 | qimgv's best idea for sorting |
| Paste an image to view | v1 | Loved in IrfanView |
| Set as wallpaper | Later | Nice to have |
| Print | Later | ImageGlass and ViewRS just built it, large surface |
| Scanner import, email, screen capture | Skip | Separate tools do this |

### Thumbnails and library

| Feature | Priority | Reason |
|---|---|---|
| Filmstrip, visible or hidden | MVP | Standard, requested in qimgv #66 |
| Grid view with adjustable size, only visible items loaded | MVP | Needed to call it a FastStone-like browser |
| Folder tree and pinned folders | v1 | Expected in browser mode |
| Disk cache with size limit and clear button | MVP | Repeat visits must be instant |
| Embedded and system thumbnails first | MVP | Fast path, safe for cloud files |
| Video thumbnails | MVP | Mixed folders need them |
| 3D thumbnails | v1 | Rare feature outside F3D |
| Thumbnails for remote folders, limited parallel reads | v1 | Must not saturate the link |
| Tags and collections | Later | Needs a database |
| Duplicate finder | Later | Separate workflow |
| Import into a library, face or content search | Skip | Conflicts with "open a folder and look" |

### Video playback

| Feature | Priority | Reason |
|---|---|---|
| Play common containers and codecs, hardware decode with fallback | MVP | Core of the pitch |
| Seek bar, exact seek, volume, mute, speed | MVP | Basic controls |
| Frame step, loop, A-B loop | Frame step and loop MVP, A-B v1 | Praised in PotPlayer and MPC-HC |
| Embedded and sidecar subtitles, track choice | MVP | Video is unusable for many without them |
| Subtitle and audio delay keys | v1 | PotPlayer users name it |
| Seek bar preview | v1 | thumbfast's popularity shows demand |
| Resume position | v1 | Celluloid #822 |
| Chapters | v1 | Small once the seek bar exists |
| HDR video tone mapping | v1 | Comes with a good video renderer |
| Picture in picture, always on top | Always on top MVP, picture in picture later | The first is one window flag |
| Playlist file support | Later | The folder is the playlist |
| Online video sites, subtitle download | Later | Keep as plugins |
| Casting to AirPlay or Chromecast | Later | 530 and 307 votes in IINA, but a large separate project |
| Discs, TV tuners, filter chains | Skip | VLC and MPC-HC serve this |

### Audio

| Feature | Priority | Reason |
|---|---|---|
| Play MP3, FLAC, AAC, Opus, Vorbis, WAV | MVP | Comes with the video engine |
| Cover art and tags | MVP | An empty window looks broken |
| Media keys and system controls | v1 | Expected for audio |
| Gapless playback, volume normalising | Later | Music player territory |
| Waveform seek bar | Later | Good for sound files, some work |
| Music library, equaliser | Skip | Separate product |

### Keyboard, mouse, interface

| Feature | Priority | Reason |
|---|---|---|
| All actions rebindable, stored in a text file | Text file MVP, editor v1 | Standard in qimgv, MPC-HC and IrfanView |
| Wheel action choice: browse, zoom or scroll | MVP | Trackers contain requests for both |
| Same keys across images, video, audio and 3D | MVP | The stated reason people use mpv for images |
| Escape leaves full screen, then closes (setting) | MVP | qimgv #37, Loupe #171 |
| Command search | v1 | MPC-HC users cannot find existing features |
| Presets for FastStone, IrfanView and mpv keys | v1 | Lowers switching cost |
| Edge panels in full screen | v1 | FastStone's signature |
| Dark, light and system theme | MVP | JPEGView #71 |
| Always on top, frameless window | MVP for on top, v1 for frameless | nomacs #607 |
| Remember window size and monitor | MVP | Expected |

### Shell integration

| Feature | Priority | Reason |
|---|---|---|
| File associations per type, chosen by the user | MVP | Needed to become the default viewer. Never force it |
| Command line: files, folders, stdin list | MVP | Cheap |
| Single instance, with a new window option | MVP | Repeated request and faster second open |
| Space bar preview from the file manager | Later | High demand (QuickLook 26,509 stars), needs a resident process |
| System thumbnail provider for new formats and 3D | Later | Useful, runs inside the shell, so crashes are costly |

### Packaging and portable mode

| Feature | Priority | Reason |
|---|---|---|
| Portable zip on Windows with settings beside the EXE | MVP | Expected by FastStone and IrfanView users |
| Installer, winget, AppImage or Flatpak, DMG | MVP: one per system | Users ask for official packages (qimgv #246) |
| Small download, target under 60 MB | MVP | 130 MB of DLLs was the first complaint about qimgv |
| Signed builds | v1 | Costs money, avoids warnings |
| No telemetry, no network use without an action | MVP | Checked by users with firewalls (https://news.ycombinator.com/item?id=43165735) |

### Plugins and scripts

| Feature | Priority | Reason |
|---|---|---|
| Run an external command on the current file | v1 | Covers most needs (qimgv, nsxiv, feh) |
| Control a running window from the command line | Later | Useful for developers |
| Decoder plugins | Later | A stable interface is a long commitment |
| Decoders in a separate restricted process | v1 | Loupe does it. Remote files raise the risk |

### Accessibility

| Feature | Priority | Reason |
|---|---|---|
| Every action reachable by keyboard | MVP | Fits the design |
| Interface scaling and high contrast | MVP | Costly to add late |
| Reduced motion setting respected | MVP | One check |
| Screen reader names for controls and file names | v1 | Depends on the UI toolkit. Very few requests found, but custom GPU interfaces often fail here |
| Translations | v1 structure, languages as contributed | JPEGView has 28 languages |
| Subtitle size and colour | v1 | Easy with a subtitle renderer |

## 9. Gaps FastMedia could own

1. One set of keys for images, video, audio and 3D, opened from any folder. EyeCanSee and Specular are close on coverage, with few users so far. The opening is polish, speed and macOS support.
2. Remote folders that feel local. Few desktop viewers browse SFTP, and no reviewed free viewer was found that combines SFTP, SMB and WebDAV with preloading and a thumbnail cache. Techniques: list first, read partial files for embedded thumbnails, preload by bandwidth, keep a disk cache.
3. Proven speed on huge folders. Publish a benchmark with 100,000 files, a NAS share and a 24 MP photo set, and include FastStone, IrfanView, JPEGView, ImageGlass and XnView MP. Run it for every release.
4. Correct HDR at no cost on Windows and macOS. BandiView charges for HDR output, ImageGlass keeps live tone mapping controls in Pro, tev targets professionals, and QuickView is Windows only.
5. A FastStone-like browser on Linux. People ask for it by name and get a list of partial answers.
6. Maintained and permissively licensed. nomacs, qimgv, oculante, Emulsion and JPEGView all show maintenance trouble. A small core with few dependencies helps.

Claims to avoid: "the first app to combine images, video, 3D and servers" (EyeCanSee does this), and "the fastest" before a benchmark exists.

## 10. Proposed MVP

- Windows first with Linux builds in the same release. macOS builds when testing hardware is available.
- Image shown before the folder is listed, directional preloading, capped cache, timing overlay.
- JPEG, PNG, WebP, GIF, BMP, TIFF, ICO, QOI, AVIF, JPEG XL, RAW preview. HEIC where the system decodes it.
- Video and audio playback in the same window and sequence, with subtitles.
- Zoom at cursor, fit and 1:1, keep zoom and position, sharp pixels.
- ICC colour management.
- Filmstrip, grid and thumbnail cache.
- Info panel, rotate, rename, delete to trash with undo, copy, show in folder.
- Rebindable keys in a text file, wheel choice, themes, always on top, single instance.
- File associations, portable zip, no telemetry.

First after the MVP: SFTP, then 3D (glTF, STL, OBJ, PLY), SMB and WebDAV, HDR output, Explorer sort order, compare, crop, resize and batch tools. The file access layer and the viewer interface should allow remote sources and 3D from the first commit, because adding them later would touch every module.

## 11. Decisions needed

1. Licence. A permissive licence limits which libraries can be bundled. libmpv and FFmpeg builds can be LGPL or GPL depending on options, and libheif and HEVC carry patent questions. The architecture study should check these terms.
2. Video engine: embed libmpv (quality, subtitles, HDR, larger download) or use FFmpeg directly (more control, more work). The size target depends on it.
3. Should 3D or SFTP move into the MVP to show the difference on day one, at the cost of a later release?
4. Is macOS a launch platform? It is the largest gap in EyeCanSee and towavue.
5. Is FastMedia a viewer with a browser, or a browser with a viewer? This file assumes that opening a file shows the viewer and opening the app alone shows the browser.

## 12. Gaps in this research

- Reddit threads could not be read.
- FastStone, XnView MP, JPEGView and PotPlayer have no reproducible speed or memory figures.
- PotPlayer's current advertising status, Eagle's import behaviour and MPC-BE's differences are unverified.
- FastStone and Windows Photos HDR behaviour was not tested.
- Competitor feature gaps come from their documentation. Absence from a README does not prove absence from the program.
