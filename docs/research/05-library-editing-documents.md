# Library, culling, editing, documents and extensions

Checked on 2026-12-27. Crate versions, dates, licences and download counts come from the crates.io API on that day, repository facts from the GitHub API. Nothing was compiled or benchmarked. "Unverified" marks a claim with no source read for it. Round one is in `01-landscape-and-features.md`, `02-formats-and-codecs.md` and `03-remote-storage.md`. Where this file disagrees with 01, it says so.

Priorities follow 01: MVP is the first public release, v1 the release that delivers the full pitch, Later is after v1, Skip means decline.

Cost is relative size, with no calendar estimate:

| Size | Meaning |
|---|---|
| S | One module, few states, easy to test |
| M | Several modules or one new screen, needs a set of test files |
| L | A subsystem with its own storage, background work and failure cases |
| XL | A product inside the product |

## 1. Main recommendations

1. Keep one SQLite catalogue as the store for everything FastMedia knows. Mirror only the fields other programs understand (stars, colour label, pick or reject, keywords) to XMP, and only after the user agrees. Section 2 has the rules.
2. Never require an import step. A folder opens with no catalogue entry, and the first rating creates one.
3. Culling is the strongest reason for a photographer to switch: a culling key mode, RAW plus JPEG pairing, 100 percent toggle, compare, and copy or move to folders on keys 1 to 9. All of it is v1 and most of it is small.
4. `trash`, the crate everybody uses for the recycle bin, was archived this month. Put file deletion behind our own trait from the first commit (section 9).
5. `turbojpeg` gives lossless rotate and crop. A pure Rust port now exists as an alternative. Rotation can often be done by changing one EXIF byte, which is safer still.
6. RAR no longer needs C++. `unrar-rs` reads from any `Read + Seek` source, so CBR can work over a server with ranged reads.
7. Comics belong in FastMedia because they are folders of pictures. PDF is an optional extra. An EPUB reader is a separate product on desktop and should be left out.
8. Extensions start as external commands and a command line. WASM decoders can follow. Do not offer dynamic library plugins.

## 2. Where metadata lives

### What other programs do

| Program | Main store | Written to files | Problems to learn from |
|---|---|---|---|
| Lightroom Classic | Catalogue | Optional. RAW gets a sidecar, JPEG, TIFF, PSD and DNG get embedded XMP ([Adobe](https://helpx.adobe.com/lightroom-classic/help/create-xmp-acr-files.html)) | Pick and reject flags reach XMP only since 13.2, as `xmpDM:pick` (1, 0, -1) and `xmpDM:good` ([ExifTool forum](https://exiftool.org/forum/index.php?msg=85176)). Older user reports say collections, stacks and virtual copies stay in the catalogue |
| Adobe Bridge | XMP plus a cache | Same split as Lightroom | The label is stored as text. When the text does not match a configured name the label turns white ([Adobe community](https://community.adobe.com/t5/bridge/labels-in-br-cc-2018-different-from-cs5-lr-classic-7-2/td-p/9668347)) |
| digiKam | SQLite: `digikam4.db`, with thumbnails, similarity and faces in separate files ([docs](https://docs.digikam.org/en/getting_started/database_intro.html)) | Chosen per field. Sidecar only, file only, or both ([docs](https://docs.digikam.org/en/setup_application/metadata_settings.html)) | Sidecars are named `image1.dng.xmp` by default, with a switch for `image1.xmp`. Mixing both names left sidecars out of step ([bug 451347](https://bugs.kde.org/show_bug.cgi?id=451347)) |
| XnView MP | Database | XMP export is a setting | Users report that ratings changed in a sidecar by another program are not noticed ([forum](https://newsgroup.xnview.com/viewtopic.php?p=163283)), and that sidecar fields were cleared ([forum](https://newsgroup.xnview.com/viewtopic.php?p=180454)) |
| FastStone | Database since 7.6 | Whether it writes ratings into files is unverified | 1 to 5 stars and a tag mark. Both survive copy and move inside the program ([ghacks](https://www.ghacks.net/2022/04/04/faststone-image-viewer-7-6-improved-performance-and-new-rating-system/)) |
| Eagle | Its own library folder | Metadata goes to JSON in that library, and files are duplicated into it (user reports: [Adobe community](https://community.adobe.com/questions-558/a-great-companion-program-for-bridge-177912), [Outliner Software](https://www.outlinersoftware.com/messages/viewm/40180)) | Files and tags are hard to use elsewhere |
| Photo Mechanic | XMP | Sidecar for RAW by default, IPTC and XMP inside JPEG, TIFF and PSD ([docs](https://docs.camerabits.com/en/support/solutions/articles/48001146198)) | Has a setting for which half of a RAW plus JPEG pair supplies metadata |
| FastRawViewer | XMP sidecar | Never changes RAW. Embedding in JPEG is opt in ([manual](https://www.fastrawviewer.com/usermanual15/xmp-metadata)) | Offers label sets for Bridge, Lightroom and custom names |

Two conclusions follow. A database alone traps the user's work. XMP alone is slow to search, cannot hold collections, and is not possible on read-only places.

### Proposed split

| Data | Catalogue | XMP | Reason |
|---|---|---|---|
| Stars | Yes | `xmp:Rating` | The specification allows -1 (rejected) and 0 to 5 ([Adobe](https://developer.adobe.com/xmp/docs/XMPNamespaces/xmp/)) |
| Pick or reject | Yes | `xmpDM:pick` and `xmpDM:good` | Keeps the star value. Read a rating of -1 as rejected too, since that is the documented meaning. Do not write -1 unless the user picks "Bridge style" |
| Colour label | Yes, as a number | `xmp:Label` as English text: Red, Yellow, Green, Blue, Purple | digiKam writes the same five words for Lightroom ([source](https://github.com/KDE/digikam/blob/master/core/libs/metadataengine/dmetadata/dmetadata_labels.cpp)). Let the user map other names, and keep unknown text unchanged |
| Keywords | Yes | `dc:subject`, plus `lr:hierarchicalSubject` for nested ones (field name from general knowledge, unverified) | Every catalogue program reads `dc:subject` (unverified) |
| Favourites, collections, resume positions, bookmarks, hashes, folder view settings | Yes | No | No shared field. Provide a JSON export |
| Ratings on servers and read-only places | Yes | Only with an explicit setting per place | Writing means uploading the file or a sidecar |
| Ratings on video, audio and 3D | Yes | A sidecar, only if the user asks | Few programs read them |

Rules:

- Reading XMP is always on. Writing asks once, at the first rating: "Keep in FastMedia only" or "Also save for other programs". The recommended default is catalogue only until the user answers. This keeps principle 8 of the UI spec ("never writes to a file without a save command").
- RAW files are never modified. They get a sidecar.
- JPEG, TIFF, PSD, PNG and DNG get embedded XMP when writing is on. A sidecar for a JPEG is mostly useless: the FastRawViewer manual notes that Bridge ignores it, and that almost no program reads sidecars for TIFF, PNG and HEIC ([manual, page 54](https://updates.fastrawviewer.com/data/FastRawViewer2-Manual-ENG.pdf)).
- Read both sidecar names. Write to the one that exists. With none, use `IMG_1.xmp` for RAW. If `IMG_1.CR2` and `IMG_1.DNG` both exist, that name is ambiguous, so use `IMG_1.CR2.xmp` and say so.
- If the file and the catalogue disagree, the newer change wins, judged by `xmp:MetadataDate` and then file time. Keep the losing value in an undo record. FastRawViewer uses the same date field and warns that some programs omit it.
- Preserve every XMP property we do not understand.
- Move, copy, rename and trash carry the sidecar and the paired JPEG along.

### Catalogue design

[`rusqlite`](https://crates.io/crates/rusqlite) 0.44.0 (2026-12-10, MIT) with the bundled SQLite, WAL mode, one writer thread. Use `catalogue.db` for user data and `cache.db` for anything that can be rebuilt (dimensions, EXIF, hashes, thumbnail index). The user can then delete the cache without losing ratings, and a backup stays small.

```sql
-- catalogue.db
place(id, kind, name);
item(id, place_id, dir, name, size, mtime_ns, quick_hash, stars, pick, label, note, changed_at);
keyword(id, parent_id, name);           item_keyword(item_id, keyword_id);
collection(id, parent_id, name, kind, query);   -- kind: manual or smart
collection_item(collection_id, item_id, position);
progress(item_id, position_ms, page, finished, seen_at);
bookmark(item_id, position_ms, label);
-- cache.db
meta(place_id, path_hash, size, mtime_ns, width, height, taken_at, tz, camera, lens,
     focal, aperture, shutter, iso, lat, lon, duration_ms, codec, phash);
```

- An `item` row exists only when the user has given the file something. Browsing writes nothing to `catalogue.db`.
- Identity is place, path, size and modification time. `quick_hash` is BLAKE3 over the size and the first and last 64 KiB. When a path disappears and the same quick hash shows up elsewhere, relink the row. Ask when there is more than one candidate.
- When FastMedia writes metadata into a file, update size, time and quick hash in the same transaction, or the row is orphaned.
- Test case: a user renames a folder in Explorer while FastMedia is closed. Ratings must survive.

### Metadata crates

| Crate | Version, date | Licence | Use | Verdict |
|---|---|---|---|---|
| [`nom-exif`](https://crates.io/crates/nom-exif) | 3.8.2, 2026-12-26 | MIT | Reads JPEG, PNG, WebP, HEIC, AVIF, TIFF, IIQ, RAF, CR3, plus MP4, MOV and MKV track data. Takes files, streams or bytes. Fuzzed ([README](https://github.com/mindeng/nom-exif)) | Main reader |
| [`kamadak-exif`](https://crates.io/crates/kamadak-exif) | 0.6.2, 2026-11-05 | BSD-2 | Mature read only EXIF parser, 8.5 million recent downloads | Fallback and cross check in tests |
| [`rawler`](https://crates.io/crates/rawler) | 0.8.0, 2026-08-30 | LGPL-2.1 | RAW metadata, already chosen in 02 | Use for RAW bodies the others miss |
| [`xmp_toolkit`](https://crates.io/crates/xmp_toolkit) | 2.0.0, 2026-12-14 | MIT/Apache | Adobe's C++ toolkit. Reads and writes XMP in many formats, reconciles old IPTC and EXIF fields, and reports whether an update will fit ([docs](https://docs.rs/xmp_toolkit/latest/xmp_toolkit/struct.XmpFile.html)). Tested on Windows, macOS and Ubuntu | Best compatibility, at the price of a C++ build. Start here for embedded writes. Use `try_close`: `close` hides write errors |
| [`gufo-xmp`](https://crates.io/crates/gufo-xmp), `gufo-jpeg`, `gufo-exif` | 0.5.x, autumn 2026 | MPL-2.0 or LGPL-2.1+ | Written for GNOME's image loader to edit files "as noninvasive as possible", down to one byte for orientation ([README](https://github.com/gufo-rs/gufo)). The XMP crate calls itself experimental ([docs](https://docs.rs/gufo-xmp/latest/gufo_xmp/)) | Best fit in spirit. Try it for orientation, watch it for XMP |
| [`xmpkit`](https://crates.io/crates/xmpkit) | 0.1.6, 2026-07-17 | MIT/Apache | Pure Rust port of the Adobe toolkit, 8 stars | Watch |
| [`little_exif`](https://crates.io/crates/little_exif) | 0.6.23, 2026-01-13 | MIT/Apache | Writes EXIF in JPEG, JXL, HEIF, AVIF, PNG, TIFF, WebP | Do not use on originals. Open issues include panics on malformed JPEG and HEIF ([#105](https://github.com/TechnikTobi/little_exif/issues/105)), unbounded memory from looping IFDs ([#107](https://github.com/TechnikTobi/little_exif/pull/107)) and errors after an unchanged save ([#93](https://github.com/TechnikTobi/little_exif/issues/93)). A HEIF corruption bug was fixed in January ([#75](https://github.com/TechnikTobi/little_exif/pull/75)). Acceptable for freshly exported files |
| [`rexiv2`](https://crates.io/crates/rexiv2) | 0.10.0, 2023-01-21 | GPL-3.0+ | Wrapper over gexiv2 and Exiv2 | Avoid: licence, age, system libraries |
| [`img-parts`](https://crates.io/crates/img-parts) | 0.4.2, 2026-11-03 | MIT/Apache | Splits JPEG, PNG and RIFF into segments | Good for removing metadata |
| ExifTool | external program | Artistic or GPL (unverified) | Widest coverage | Optional: use the user's copy for full EXIF editing. The Rust port [`exiftool-rs`](https://crates.io/crates/exiftool-rs) is GPL-3.0+ and runs ExifTool's Perl modules in a built-in interpreter |

Sidecars need no toolkit: parse and write them with [`quick-xml`](https://crates.io/crates/quick-xml), which 03 already uses for WebDAV.

### Safe writes

1. Change only the XMP packet. Leave the EXIF block alone when saving a rating, so maker notes with fixed offsets cannot break.
2. If the new packet fits in the padding of the old one, it could be patched in place. Prefer the safer route below anyway, because a power cut during an in place write damages the only copy.
3. Write the full new file to a temporary name in the same folder, flush it, then reopen it. Check that the image data bytes are identical to the original and that the metadata parses.
4. Swap: `ReplaceFileW` on Windows, which is built to keep attributes and access lists ([Microsoft](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew)), and `rename` on Linux and macOS after copying permissions and extended attributes.
5. Keep the file's modification time as an option, off by default. digiKam warns that hiding the change can confuse programs that watch file times.
6. Queue writes and join repeated changes for about one second, so holding a rating key across 200 files does not rewrite each file twice.
7. JPEG stores a packet above roughly 64 KB in a separate extended form (unverified). If one is present, leave it to `xmp_toolkit` or refuse.
8. Never write into a cloud placeholder file. Ask first, because it forces a download.

### Organising features

| Feature | Priority | Reason | Rust route | Cost |
|---|---|---|---|---|
| Mark (the Q key in the UI spec) | MVP | The minimum needed to pick files, and FastStone users know it | Row in the catalogue | S |
| Stars 1 to 5 | v1 | Requested in three trackers (01, section 7) | Catalogue, then XMP | S, M with XMP writing |
| Pick and reject | v1 | Core of culling | Catalogue, `xmpDM:pick` | S |
| Colour labels, five | v1 | Same table as stars, and photographers use both | Catalogue, `xmp:Label` | S |
| Favourite folders and servers | v1 | Faster than a tree | Catalogue | S |
| Keywords with completion | Later | Needs a panel, rename and merge | Catalogue, `dc:subject` | M |
| Manual collections | Later | Also a list of remote and local files together, which few viewers can do | Catalogue | M |
| Smart collections (saved filter) | Later | Nearly free after search exists | Stored query | S |
| Full EXIF and IPTC editor | Later | Narrow audience, high risk | `xmp_toolkit` or the user's ExifTool | L |
| Faces, scene recognition | Skip | Conflicts with "open a folder and look" | | |

## 3. Search, filter, map and timeline

### Two different jobs

Filtering the open folder must need no index. Keep names in memory and scan them on each keystroke. 100,000 names of 30 bytes are 3 MB, which is a few milliseconds of work (estimate, not measured). Type, size and date come from the directory entry. Fields that need the file opened (camera, stars, dimensions) fill in from `cache.db` and a background reader, and the status bar shows how many files are still unread.

Searching across places needs an index:

| Option | Good | Bad | Verdict |
|---|---|---|---|
| SQLite columns with plain indexes | Date, camera, lens, stars, size and GPS ranges are ordinary queries | No substring search on names | Use |
| SQLite FTS5 with the `trigram` tokenizer | Substring search, and it speeds up `LIKE` and `GLOB`. Same file and transaction as the rest | Full text queries under 3 characters match nothing ([docs](https://sqlite.org/fts5.html)). Fall back to a scan for those | Use for names, keywords and notes |
| [`tantivy`](https://crates.io/crates/tantivy) 0.27.0 (MIT) | Fast ranked text search | A second index to keep in step with SQLite. Useful only for the contents of documents | Skip |

### Indexing rules

- Nothing is indexed until the user opens a folder or adds a library folder. No scan of the whole disk.
- Commit in batches of about 500 rows and resume after a restart.
- [`notify`](https://crates.io/crates/notify) 9.0.1 watches open and library folders. Watchers miss changes while the program is closed, so compare directory times at start.
- Local traversal: [`dua-core`](https://crates.io/crates/dua-core) 7.1.0 (MIT). `jwalk` now points to it.
- Rough size: 1 million files at 300 to 500 bytes per row gives 300 to 500 MB with indexes and trigrams (estimate).

Remote servers:

- copyparty can answer the search itself (03). Send the query to the server when `-e2d` is on and mark the result as "from server".
- Elsewhere, index names and sizes from listings the user has already opened. A full crawl is a command the user starts per place, with a count and a stop button.
- EXIF needs one or two ranged reads per file. For 10,000 photos that is thousands of requests, so make it opt in per place and never run it on S3 without asking, because requests cost money there.

### Query language

Extend the terms in the UI spec: `type:video`, `rating:3`, `>10mb`, `taken:2025-03`, `camera:"X-T5"`, `lens:35`, `iso:>3200`, `w:>4000`, `label:red`, `pick:yes`, `near:here`. Parse by hand. The same parser serves the filter field, smart collections and the command line.

### Map and timeline

- The operator of the public OpenStreetMap tiles requires a distinct User-Agent, visible attribution and local caching, and forbids prefetch and offline features ([policy](https://operations.osmfoundation.org/policies/tiles/)). A map view also tells a third party where the user's photos were taken. It has to be off until the user turns it on.
- [`walkers`](https://crates.io/crates/walkers) 0.68.0 is a good tile map, for egui only. [`galileo`](https://crates.io/crates/galileo) 0.2.1 is toolkit independent and has not been released since July 2025. With our own GPU canvas, drawing raster tiles is contained work.
- [`reverse_geocoder`](https://crates.io/crates/reverse_geocoder) 4.1.1 (March 2024) turns coordinates into a town name offline.
- A timeline is the grid sorted by capture date with month headers and a scrubber. It needs `taken_at` for every file, so it depends on the background reader. Fall back to file time and mark those entries.

| Feature | Priority | Reason | Rust route | Cost |
|---|---|---|---|---|
| Filter open folder by name, type, size, date | MVP | 01 has it as v1. It needs no index, so move it up if time allows | In-memory scan | S |
| Filter by stars, label, pick | v1 | Culling is pointless without it | Catalogue | S |
| Filter by camera, lens, ISO, dimensions | v1 | Needs the background reader, which the info panel shares | `nom-exif`, `cache.db` | M |
| Search across library folders and servers | v1 | Wharf has it for names | FTS5 trigram, copyparty search | M |
| Group the grid by day or month | v1 | Cheap form of a timeline | Sort key plus headers | S |
| Full timeline with scrubber | Later | Needs complete dates | Same | M |
| GPS link to a map site | v1 | One click, nothing sent on its own | [`open`](https://crates.io/crates/open) 5.4.5 | S |
| Place name in the info panel | Later | Works offline | `reverse_geocoder` | S |
| Map view with clusters | Later | Privacy and tile provider decision | Own tile layer, cached | L |
| Search inside document text | Skip | Another product | | |

## 4. Duplicates, similar images and the storage analyser

### Exact duplicates

Group by size, hash the first 64 KiB, then hash the whole file for the survivors with [`blake3`](https://crates.io/crates/blake3) 1.8.9. Wharf plans the same stages (`docs/LIBRARY_PLAN.md`, section 7). Leave out hard links and treat a RAW plus JPEG pair as one item.

### Similar images

How czkawka works, from [its source](https://github.com/qarmin/czkawka/blob/master/czkawka_core/src/tools/similar_images/core.rs): decode each image in parallel, compute a perceptual hash with `image_hasher`, cache hashes on disk with the hash settings as part of the cache name, put unique hashes in a BK-tree with Hamming distance, then collect groups under a threshold. Flat hashes that would match everything are dropped. It can also test rotated and mirrored variants.

Can [`czkawka_core`](https://crates.io/crates/czkawka_core) 12.0.2 be reused? It is MIT, has no interface code, and its README says it is meant to be embedded. I would still not depend on it:

- It decodes images with its own library, `imagia`, first published on 2026-12-12. FastMedia would ship two sets of decoders.
- It brings in Symphonia, PDF, 7z, font and translation crates for tools we do not need ([Cargo.toml](https://github.com/qarmin/czkawka/blob/master/czkawka_core/Cargo.toml)), and asks for Rust 1.99.
- It walks and caches the file system itself, so it cannot see servers or our thumbnails.
- Its video comparison calls an `ffmpeg` program at run time.

Use [`image_hasher`](https://crates.io/crates/image_hasher) 4.0.2 (MIT/Apache) directly, by the same author. Hash the cached thumbnail, so an indexed folder needs no new decoding. Its gradient algorithm is described as fast and more tolerant of changes than the plain mean ([docs](https://docs.rs/image_hasher/latest/image_hasher/enum.HashAlg.html)). For up to about 100,000 images, comparing every pair of 64-bit hashes is 5 billion simple operations, a matter of seconds on several cores (estimate), so no tree or vector index is needed at first. Run czkawka on the same folders in tests as a reference.

The screen matters more than the hash: show groups side by side with size, resolution, format and date. Preselect everything except the largest file, send deletions to the trash, and never delete without a click.

### Storage analyser

Wharf has a treemap, a ring chart, the biggest files and folders, and duplicates. For FastMedia:

- Local scan with `dua-core`. Remote scan through `Storage::list`, with a warning on S3 and FTP.
- Keep the tree in flat arrays (name offset, size, type, child range) and draw while the scan runs.
- The squarified layout is short. The existing crates are tiny ([`driveleaf-treemap`](https://crates.io/crates/driveleaf-treemap) 0.1.0) or old ([`treemap`](https://crates.io/crates/treemap), 2019), so write it.
- Fast scans of NTFS through the file table need administrator rights (unverified). Skip.

It is a good tool in the wrong program for most users: WinDirStat exists, and nobody asked for it in the trackers read for 01. It matches Wharf, and it is useful on servers, where desktop tools do not reach.

| Feature | Priority | Reason | Rust route | Cost |
|---|---|---|---|---|
| Exact duplicates in chosen folders | Later | Separate workflow, small once hashing exists | `blake3`, `rayon` | M |
| Similar images | Later | Good follow up to culling | `image_hasher` | M |
| Similar videos | Skip | Needs many decoded frames. czkawka does it | | |
| Storage analyser, treemap and biggest files | Later | Parity with Wharf, strongest on servers | `dua-core`, own layout | M |
| Ring chart | Skip | A second view of the same data | | |

## 5. Light editing

### Lossless JPEG

| Route | State | Notes |
|---|---|---|
| Change the EXIF orientation value | One value in place | Works for JPEG, HEIC (with care) and TIFF. No pixel changes, no quality loss. Some old programs ignore it |
| [`turbojpeg`](https://crates.io/crates/turbojpeg) 1.6.0, Unlicense or MIT | Wrapper over libjpeg-turbo | `Transform` offers rotate, flip, crop, `perfect`, `trim` and `copy_none` ([docs](https://docs.rs/turbojpeg/latest/turbojpeg/struct.Transform.html)). Needs CMake and NASM |
| [`libjpeg-turbo-rs`](https://crates.io/crates/libjpeg-turbo-rs) 0.10.2, MIT/Apache, first release March 2026 | Pure Rust port with a `transform` function that keeps EXIF and ICC by default ([README](https://github.com/developer0hye/libjpeg-turbo-rs)) | 187,000 recent downloads and 96 open issues. Its own notes give no memory safety guarantee, and say fixes are not yet released. Compare against C output before trusting it |

Rules for lossless work:

- Lossless transforms move blocks of 8 or 16 pixels. If the width or height is not a multiple of the block, the edge cannot move and leaves an odd strip unless it is trimmed. Use `perfect` first. If it fails, offer "trim up to 15 pixels" or "save a copy with recompression". Do not trim silently.
- Lossless crop starts on a block boundary. Show the snapped rectangle while dragging.
- After a pixel transform, reset the orientation value to 1, update the stored dimensions, and rewrite or remove the EXIF thumbnail.
- For RAW, store orientation in the sidecar.
- The default for the L and R keys should be the orientation value for formats that have one, with the pixel transform as a setting.

### Editing model

Keep edits as a short list of operations (rotate, crop, straighten, resize, adjust, annotate) applied by shaders for the preview and by one CPU path for export at full size. Undo removes the last operation. The list lives in memory, as the UI spec already says, and is lost after Save or Discard. Storing edit lists beside files would create another private format that no other program reads, so skip it.

- Save writes the original file, using the temporary file route in section 2. The first save asks once whether to replace or make a copy.
- Save a copy is the suggested action for any change that recompresses.
- RAW and HEIC cannot be overwritten. Export to JPEG, PNG, TIFF, WebP or AVIF. 02 advises against shipping an HEVC encoder.
- Encoders: [`jpeg-encoder`](https://crates.io/crates/jpeg-encoder) 0.7.1 or turbojpeg, `png`, [`ravif`](https://crates.io/crates/ravif) 0.13.0, `tiff`. `image-webp` for lossless WebP. Lossy WebP needs the libwebp wrapper [`webp`](https://crates.io/crates/webp) 0.3.1. Avoid `jpegli-rs`, `zenjpeg` and `gifski`, which are AGPL-3.0.
- Keep the ICC profile, EXIF and XMP on export unless the user strips them. Warn when an HDR gain map would be lost.
- Resize in linear light with `fast_image_resize` (02). Offer pixels, percent, longest side and presets.

### Redaction

A blur over text can sometimes be reversed, so a filled rectangle must be the default and blur or pixelate the second choice. The export must be flattened, and the EXIF thumbnail, any embedded preview and the XMP history removed, because an old thumbnail can still show what was hidden. Test this with a file that has a thumbnail.

### What viewer users expect

FastStone's page lists crop, resize, curves, levels, clone stamp, healing brush, red eye, a drawing board and screen capture ([features](https://www.faststone.org/FSViewerDetail.htm)). IrfanView lists lossless rotate and crop, a paint panel, watermark and screen capture ([features](https://www.irfanview.com/main_what_is_engl.htm)). The dividing line proposed here: work done on one picture in under a minute belongs in the viewer. Anything with a brush, a selection or a layer belongs in an editor, which FastMedia opens with one key.

| Feature | Priority | Reason | Rust route | Cost |
|---|---|---|---|---|
| Rotate and flip, lossless | MVP | Most common fix | Orientation value, then `turbojpeg` | S |
| Crop with ratio presets, lossless for JPEG | v1 | Requested in Loupe and qimgv | `turbojpeg` or re-encode | M |
| Straighten with a grid | v1 | Shares the crop tool | Shader and CPU resample | S |
| Resize and save as | v1 | Daily use in IrfanView | `fast_image_resize` | S |
| Exposure, contrast, saturation, temperature, sharpen | v1 | Shader work with instant preview | WGSL plus a CPU match | M |
| Levels and curves | Later | FastStone has both. A lookup table and one panel | WGSL lookup | M |
| Undo and redo in the session | v1 | Trust | Operation list | S |
| Arrows, boxes, text, highlight | Later | Loupe #446 has 10 votes | Own overlay, text through the UI toolkit | M |
| Redact by fill, pixelate or blur | Later | Privacy before sharing. Ship with annotations | Shader, export rules above | S |
| Paste an image, then crop, annotate and save | v1 for paste | Covers most screenshot use without capture code | [`arboard`](https://crates.io/crates/arboard) 3.7.0 | S |
| Red eye removal | Skip | Modern phones avoid it, and editors do it | | |
| Clone, heal, layers, selections, effects, frames | Skip | Editor territory | | |
| Screenshot capture | Skip for now | [`xcap`](https://crates.io/crates/xcap) 0.11.0 covers Windows, macOS and X11, with gaps on Wayland ([README](https://github.com/nashaofu/xcap)). All three systems have a capture tool that puts the result on the clipboard | `xcap`, or the desktop portal through [`ashpd`](https://crates.io/crates/ashpd) | M |

## 6. Batch tools

One job model serves every batch tool: a list of inputs, a recipe, an output rule, a dry run and a report. The command line in section 10 runs the same recipes.

- Dry run first. The table shows old name, new name, size change and conflicts. Nothing starts while a conflict is unresolved.
- Output goes to a new folder by default. Replacing originals is a separate switch that sends the old files to the trash.
- Skip failures, continue, and list them at the end with the reason.
- Limit parallel jobs by memory as well as cores: a 60 MP image needs 240 MB as 8-bit RGBA.
- Keep recipes as readable TOML so they can be shared.

Batch rename:

- Tokens: `{name}`, `{ext}`, `{n:4}`, `{taken:%Y-%m-%d}`, `{camera}`, `{lens}`, `{w}`, `{parent}`, find and replace, optional regular expression, and case change.
- Rename in two steps through temporary names, so `a` to `b` and `b` to `a` works. Handle a case-only change on Windows and macOS.
- Rename the sidecar and the paired JPEG together with the RAW file.
- Write the old and new names to the undo journal before the first rename.

Quick folders: FastStone uses 1 to 9 for destinations, and pressing C or M twice repeats the last copy or move ([features](https://www.faststone.org/FSViewerDetail.htm)). qimgv shows a panel and takes the same keys ([README](https://github.com/easymodo/qimgv)). Add named targets, a target on a server, "create a subfolder here", and a short on-screen confirmation with Undo. After a move, go to the next file.

| Feature | Priority | Reason | Rust route | Cost |
|---|---|---|---|---|
| Copy to and move to, with 9 quick targets | v1, early | The most useful sorting feature in both programs | Section 9 file operations | S |
| Batch rename with dry run and undo | v1 | A favourite of FastStone users | Own code, [`jiff`](https://crates.io/crates/jiff) 1.1.1 for dates | M |
| Batch convert and resize | v1 | IrfanView and FastStone users depend on it | Shared recipe engine | M |
| Batch lossless rotate by EXIF | v1 | Small addition | `turbojpeg` | S |
| Strip metadata, with "location only" | v1 | Privacy. Keep ICC and orientation, or colours and rotation change | `img-parts` for JPEG and PNG | S |
| Set as wallpaper | Later | Small. [`wallpaper`](https://crates.io/crates/wallpaper) 3.2.0 dates from 2021, so call the system directly | `windows`, AppKit, `ashpd` wallpaper portal | S |
| Print one image or a grid | Later | Large surface, and no good cross-platform crate was found. Build a PDF and hand it over | [`krilla`](https://crates.io/crates/krilla) 0.8.2, `ashpd` print portal, native dialogs on Windows and macOS | L |
| Contact sheet to image or PDF | Later | Reuses the grid layout | `krilla` | M |
| Watermark | Later | Reuses the text overlay | | S |
| System share sheet, attach to email | Later | Differs on each system. Linux has an email portal and no general share sheet (unverified) | `windows`, AppKit, `ashpd` | M |
| Scanner import, slideshow to video or EXE | Skip | Declined in 01 | | |

## 7. Culling workflow

### What the specialists do

- Photo Mechanic shows the JPEG stored in the RAW file. Number keys can set stars or colour classes, T tags a picture ([Camera Bits notes](https://home.camerabits.com/wp-content/uploads/2023/06/Photo_Mechanic_101_Notes.pdf)), Z toggles zoom, and two pictures can zoom together ([preview docs](https://docs.camerabits.com/en/support/solutions/articles/48001144384)).
- FastRawViewer renders the RAW data and offers focus peaking on P in two modes: strong edges and fine detail. It moves rejects to a `_Rejected` subfolder in place of deleting, since cards and network drives often have no recycle bin. It joins RAW and JPEG files with the same name by default ([manual](https://updates.fastrawviewer.com/data/FastRawViewer2-Manual-ENG.pdf), pages 41 to 52).
- Lightroom has pick and reject flags, stars, labels and stacks.

### Proposal

- The camera's embedded JPEG is what the user judges, as in Photo Mechanic. Label the picture "camera preview", since clipped highlights in it may be recoverable in the RAW. A key loads the RAW rendering (02).
- The embedded preview is not full size on every camera. When it is smaller, the 100 percent toggle must decode the RAW and must not show an enlarged preview as if it were 100 percent.
- Add a culling key mode, because digits are fit modes in the UI spec. In this mode 0 to 5 set stars, 6 to 9 set labels, P picks, X rejects, U clears, and each command moves to the next picture unless Shift is held. Photo Mechanic also lets the user choose what digits do. Show the mode in the status line.
- Pair by same folder and same file stem, ignoring case. The pair is one item in the grid with a small "RAW+JPG" text. Rating applies to both, moves and deletes take both, and a filter shows one kind only. Allow turning it off.
- Group bursts by capture time: same camera, gap under 1 second, using the sub-second EXIF field when present. Collapse to one cell with a count. The manual threshold is a slider.
- Rejecting never deletes. "Move rejects" asks once at the end, shows the count, and sends them to the trash or to `_Rejected` where there is no trash.
- Focus peaking is a small edge filter in a shader. It must run on full resolution pixels, because a reduced copy hides the difference between sharp and soft.
- 100 percent on the same spot across pictures (01 lists keep zoom and position as MVP) plus preloaded full size neighbours is what makes focus checks quick. Preload full size only in this mode, within the cache limit.

| Feature | Priority | Reason | Rust route | Cost |
|---|---|---|---|---|
| Embedded preview, instant next | MVP | Already planned | `rawler` | in 02 |
| 100 percent toggle at the cursor | MVP | Already planned as Z | Viewer | S |
| Culling key mode with auto advance | v1 | Turns a viewer into a culling tool | Command contexts | S |
| RAW plus JPEG pairing | v1 | Without it every shot appears twice | Listing step | M, touches all file actions |
| Compare 2 to 4, winner stays | v1 | FastStone, nomacs and XnView users expect it | Viewer | M |
| Move rejects, `_Rejected` folder | v1 | Safe on cards and servers | Section 9 | S |
| Focus peaking | Later | Cheap, for a small group | WGSL | S |
| Burst grouping | Later | Needs dates for the whole folder | `cache.db` | M |
| Copy from card with folder pattern and verify | Later | Photo Mechanic's ingest. Useful after the transfer queue | Section 9, `blake3` | M |
| Over and under exposure overlay | Later | One shader | WGSL | S |
| Automatic picks (blink, blur scoring) | Skip | Models, size and trust | | |

## 8. Video and audio extras

libmpv provides most of this. Check commands against the pinned version: [input commands](https://github.com/mpv-player/mpv/blob/master/DOCS/man/input.rst), [options](https://github.com/mpv-player/mpv/blob/master/DOCS/man/options.rst).

| Feature | Priority | Reason | Route | Cost |
|---|---|---|---|---|
| Frame step forward and back | MVP | One command each: `frame-step`, `frame-back-step` | libmpv | S |
| Save the current frame, with or without subtitles | v1 | `screenshot-to-file`, or `screenshot-raw` for the clipboard. Name files `video 00.12.34.567.png` | libmpv | S |
| A-B loop | v1 | `ab-loop`, `ab-loop-a`, `ab-loop-b` | libmpv | S |
| Chapters on the seek bar | v1 | `chapter-list` property | libmpv | S |
| Resume position | v1 | Store in our `progress` table. mpv's own option saves on quit and would keep a second store. Do not offer resume under about 5 minutes or past 95 percent | Catalogue | S |
| Second subtitle track | v1 | `secondary-sid` exists. Wharf has it | libmpv | S |
| Synced lyrics from `.lrc` and tags | v1 | Small format, Wharf has it | Own parser, `lofty` | S |
| Gapless audio | v1 | `gapless-audio` is `weak` by default, which already keeps the device open for matching formats. 01 said Later | libmpv playlist | S |
| Volume levelling from ReplayGain tags | v1 | `replaygain` option | libmpv | S |
| Media keys and system now-playing panel | v1 | [`souvlaki`](https://crates.io/crates/souvlaki) 0.9.3 (MIT) | | S |
| Playlist files: open and save M3U8 | v1 | mpv reads them. Write our own saver, since [`m3u`](https://crates.io/crates/m3u) is from 2017 | Own code | S |
| Bookmarks with a note | Later | Table exists | Catalogue | S |
| Next episode from file names, "up next" | v1 for next, Later for the show page | Wharf's rules are documented in `docs/SERIES.md` and can be ported with their test names | Own parser | S, then M |
| Skip intro from chapter names | Later | Works only when chapters are named | Chapters | S |
| Clip export without re-encoding | Later | See below | FFmpeg program | M |
| GIF or WebP export of a selection | Later | Needs a size preview. `gifski` is AGPL-3.0, so use the `gif` crate with a palette step | `gif`, `image-webp` | M |
| Online subtitle search | Later | See below | REST | M |
| Online lyrics | Later | LRCLIB needs no key and asks for a User-Agent naming the app ([docs](https://lrclib.net/docs.md)) | REST, off by default | S |
| Equaliser | Later | 01 said skip. An mpv audio filter plus ten sliders. Check that the filter exists in the LGPL build | libmpv `af` | S |
| Audio visualiser | Later | An mpv filter graph can draw one. A shader version needs decoded samples from a second pass with `symphonia` | libmpv or `symphonia`, `realfft` | M |
| Waveform seek bar | Later | Useful for sound files | `symphonia` | M |
| Music library by album and artist | Skip | A music player. Wharf calls it the biggest item in its plan | | XL |
| Posters and episode data from the internet | Skip | Sends folder names to a third party | | |
| Casting | Later | See below | | L |

Clip export: a cut that copies the stream normally starts at the previous keyframe. LosslessCut documents this and calls its own exact mode experimental ([troubleshooting](https://github.com/mifi/lossless-cut/blob/master/docs/troubleshooting.md)). Show keyframes on the seek bar and snap to them. mpv's `dump-cache` can write a cached range, and its manual says it was meant for small excerpts, freezes the player on large ones and may be removed in part, so do not build on it. Run a separate `ffmpeg` program with [`ffmpeg-sidecar`](https://crates.io/crates/ffmpeg-sidecar) 2.7.1 (MIT), found on the system or fetched on request.

Online subtitles: OpenSubtitles states 5 downloads per day without an account and 20 with a free one ([help](https://opensubtitles.tawk.help/article/about-the-api)). Every request carries an application key, which is public in an open source program. Matching by file hash needs only the first and last 64 KiB plus the size (Wharf `docs/LIBRARY_PLAN.md`), so it works on servers.

Casting: Google Cast lists MP4, WebM, MP2T, MP3, OGG and WAV. MKV and HEIC are not listed, codecs depend on the device, and still images are limited to 1280x720 ([Google](https://developers.google.com/cast/docs/media)). So casting needs a server on the local network that serves the file, conversion of subtitles, and often a transcode. Crates: [`cast-sender`](https://crates.io/crates/cast-sender) 0.4.1 (MIT, released today) or [`rust_cast`](https://crates.io/crates/rust_cast) 0.21.0, and [`rupnp`](https://crates.io/crates/rupnp) 3.0.0 for DLNA. AirPlay had the most votes in IINA and no mature sender crate was found. Begin with DLNA and Cast for files the device can play directly, and say plainly when it cannot.

## 9. File operations and transfers

### Trash

[`trash`](https://crates.io/crates/trash) 5.4.2 was released on 2026-12-13 as "the final planned release", with no further security fixes, and its repository is archived ([README](https://github.com/Byron/trash-rs)). A fork named [`trash2`](https://crates.io/crates/trash2) 5.8.0 calls itself the maintained successor. It was created on 2026-12-26 and has 1 star, so it has no track record. Do not adopt it yet.

Pin `trash` 5.4.2 behind our own `Trash` trait for the MVP, and plan to replace it with direct calls:

| System | Delete | Undo |
|---|---|---|
| Windows | `IFileOperation` through the `windows` crate | `trash::os_limited` can list and restore |
| Linux | Freedesktop trash folders, or the portal inside Flatpak through `ashpd` | `trash::os_limited` can list and restore |
| macOS | `trashItemAtURL`, which returns the new location (unverified) | The crate has no restore here. Call the system function and move the file back |

A drive may have no trash (USB sticks, network shares). Then ask before a permanent delete, or move to `_Rejected`. Servers never get a silent delete.

### Undo journal

One journal for rename, move, copy, trash, rating and rotate. Each entry stores the reverse action and the size and time of the result. Before undoing, check that the file still matches. Keep it in `catalogue.db`, so undo survives a crash. Undoing a copy sends the copy to the trash. FastRawViewer supports undo for ratings, copies, moves and rejects, which is the right scope.

### Copies and conflicts

- Same volume: rename. Else copy to `name.part`, flush, compare size, rename, and only then delete the source of a move. [`reflink-copy`](https://crates.io/crates/reflink-copy) 0.1.35 makes instant copies on file systems that support it.
- Conflict dialog: both pictures side by side, with size and date. Choices are keep both, replace, skip, and the same for all. Identical content is skipped with a note. FastStone also shows both images.
- Keep modification times. Refuse to move a folder into itself.
- Name problems when copying from Linux servers to Windows: `:`, `?`, trailing dots, `CON`, and two names that differ only in case. Offer a cleaned name.

### Transfer queue

03 puts the queue after the first remote release, which still holds. Design notes from Wharf's queue: one row per file with state, bytes done, source version (size, time, ETag) and error, kept in SQLite. Two running transfers per server by default. Pause everything while a video plays from the same server. Resume downloads with a range request when the version matches. Resume uploads where the protocol allows it: up2k on copyparty, multipart on S3, append on SFTP. WebDAV restarts. Server to server streams through the computer unless both ends are the same place and it can copy itself.

| Feature | Priority | Reason | Route | Cost |
|---|---|---|---|---|
| Rename, trash with undo, copy, move (local) | MVP | Daily use | Own module, `trash` behind a trait | M |
| Conflict dialog | MVP in simple form, v1 with pictures | Data loss without it | Own | S |
| New folder, drag and drop in and out | v1 | A browser without it feels broken | UI toolkit | M |
| Save a copy from a server, with progress | v1 | From 03 | `Storage` | S |
| Rename and delete on servers | v1 | Culling on a NAS | `Storage` | S |
| Persistent queue with pause and resume | Later | Wharf parity | SQLite, own runner | L |
| Upload and server to server copy | Later | Same queue | Own | M each |
| Two-way folder sync | Skip | Different product, high risk | | |

## 10. Documents and archives

### Archives as folders

An archive should be a `Storage` in the trait from 03. Pictures, video and nested folders inside it then work everywhere, and a comic is an archive opened in reading mode.

| Format | Crate | Reads from a server | Notes |
|---|---|---|---|
| ZIP, CBZ | [`zip`](https://crates.io/crates/zip) 9.10.1 (MIT), or [`rc-zip`](https://crates.io/crates/rc-zip) 5.4.1 which leaves input to the caller | Yes. Read the end, the directory, then one member | Members are independent, so paging is quick. Names in old archives may use a local code page: use [`chardetng`](https://crates.io/crates/chardetng) 1.0.0 with [`encoding_rs`](https://crates.io/crates/encoding_rs) |
| 7Z, CB7 | [`sevenz-rust2`](https://crates.io/crates/sevenz-rust2) 0.30.0 (Apache-2.0). The original `sevenz-rust` is unmaintained | `ArchiveReader` takes any `Read + Seek`, with a memory limit option ([docs](https://docs.rs/sevenz-rust2/latest/sevenz_rust2/struct.ArchiveReader.html)) | A solid block has to be decoded from its start. Unpack it once to a disk cache |
| RAR, CBR | [`unrar-rs`](https://crates.io/crates/unrar-rs) 0.16.15 (2026-12-24) | `RarArchive::open` takes any `Read + Seek`. Listing reads headers only, and one member can be read alone ([docs](https://docs.rs/unrar-rs/latest/unrar_rs/)) | Pure Rust, derived from the UnRAR source. First release August 2026 |
| TAR, CBT | [`tar`](https://crates.io/crates/tar) 0.4.47 | Plain tar can be walked header by header. A compressed tar needs a full pass | Cache the member offsets |

RAR choices:

| Crate | Licence | State | Verdict |
|---|---|---|---|
| `unrar-rs` 0.16.15 | Apache-2.0 plus the UnRAR restriction since 0.11.0 ([licence section](https://github.com/scryer-media/rarpar/blob/main/crates/unrar-rs/README.md)) | Active, 53,000 recent downloads, 10 stars | First choice, as an optional feature |
| [`rarchive`](https://crates.io/crates/rarchive) 0.1.2 | MIT | November 2026. States that it uses no UnRAR. `open` takes a path only ([docs](https://docs.rs/rarchive/latest/rarchive/struct.Archive.html)) | Cleanest licence. Consider adding a reader input upstream |
| [`unrar`](https://crates.io/crates/unrar) 0.5.8, [`unrar-ng`](https://crates.io/crates/unrar-ng) 0.7.7 | MIT/Apache wrapper, UnRAR C++ code | Path only, front to back only ([README](https://github.com/muja/unrar.rs)) | Reference in tests |

The UnRAR terms forbid using the code to build a RAR compressor. Its text must ship with the program. If FastMedia becomes GPL-3.0, that restriction is a problem (02, section 2.6), and `rarchive` is the way out.

Safety: never build a path on disk from a member name without cleaning it (`..`, absolute paths, drive letters). Limit total unpacked size, member count and compression ratio. Reading an encrypted archive asks for the password and keeps it in memory only.

### Comics

Sort pages in natural order and skip `__MACOSX`, `Thumbs.db` and files that are not images. Read `ComicInfo.xml` for title, number, page count and right to left (`Manga` field, unverified). Modes: single page, two pages with a separate cover, right to left, and webtoon as one tall strip with no gaps at fit width. A spread page (wider than tall) shows alone. Decode 2 pages ahead and 1 behind. The strip needs the tile path from 02, because joined pages exceed texture limits. Remember page and mode per item. At the last page, offer the next volume using Wharf's `ComicNumber` rules (`docs/SERIES.md`).

### PDF, EPUB and text

- PDF: [`hayro`](https://crates.io/crates/hayro) 0.10.0 (Apache/MIT) renders pages in pure Rust. Its README expects almost any PDF that works in Chrome or Firefox to render, and lists timeouts and high memory on hostile files as open work. Text selection and forms are outside its scope ([README](https://github.com/LaurenzV/hayro)). That is enough to look at a PDF in a mixed folder, and too little for a reader. [`pdfium-render`](https://crates.io/crates/pdfium-render) 0.9.8 is the fallback, about 4 MB compressed per platform (02). Run either in the helper process. 01 says skip and 02 says later: go with Later, view only, as an optional feature.
- EPUB: opening the package is easy with [`rbook`](https://crates.io/crates/rbook) 0.7.13 (Apache-2.0). The `epub` crate is GPL-3.0+. Showing it means an HTML and CSS engine with pagination. [`blitz`](https://github.com/DioxusLabs/blitz) is in beta, and no paginated reader built on it was found. A system web view adds a second rendering stack on three systems. Wharf uses Readium, which has no Rust desktop version that I found. Skip it, and show the cover with "open in another app".
- Text: a read-only view for `.txt`, `.nfo`, `.srt`, `.log` and similar, with encoding detection and a 10 MB limit, so that a file on a server can be read without downloading it by hand. Markdown ([`pulldown-cmark`](https://crates.io/crates/pulldown-cmark) 0.13.6) and code colours ([`syntect`](https://crates.io/crates/syntect) 5.3.0) add megabytes of syntax data (unverified) for something every editor does.

| Feature | Priority | Reason | Cost |
|---|---|---|---|
| ZIP and CBZ as folders, local | v1 | Frequent request (ImageGlass #254, qimgv #185) | M |
| Same over a server | v1 | Falls out of `read_at`, and few desktop programs do it | S |
| CB7, CBT, CBR | v1 | Same interface, solid cache needed | M |
| Comic modes: two pages, right to left, webtoon | v1 | BandiView charges for webtoon mode (01) | M |
| Comic shelf with covers and read counts | Later | Wharf has it. A library feature | M |
| Extract to a folder | Later | File manager job, small once the queue exists | S |
| Create or edit archives | Skip | Other tools | |
| Plain text view | Later | Convenience in server folders | S |
| Code colours, markdown | Skip | Better as an external program | |
| PDF, view only | Later, optional feature | Mixed folders contain them | M |
| EPUB reader, MOBI | Skip | A separate reader product on desktop | XL |

## 11. Extending the program

| Option | Isolation | Speed | Upkeep | Verdict |
|---|---|---|---|---|
| External command with placeholders (`{path}`, `{name}`, `{selection}`) | Separate process | Process start each time | Almost none | v1. Covers editors, ImageMagick and scripts. Pass arguments as a list, never through a shell string, since file names on servers are not trusted |
| Command line and headless mode | n/a | n/a | Small if it shares the batch engine | Opening files MVP, the rest v1 |
| Control of a running window over the single instance channel (`fastmedia ctl next`) | n/a | Fast | Small | Later |
| WASM component decoders with [`wasmtime`](https://crates.io/crates/wasmtime) 52.0.1 (Apache-2.0 with LLVM exception) | Sandbox, no file or network access by default | Slower than native and pixels must be copied out. No figure found for image decoders | A versioned interface to keep stable. Binary size cost unverified | Later. Zed compiles its extensions to WASM components ([docs](https://github.com/zed-industries/zed/blob/main/docs/src/extensions/developing-extensions.md)), which shows a desktop Rust program can do this |
| [`extism`](https://crates.io/crates/extism) 1.42.0 (BSD-3) | Same, built on WASM | Copies through its own memory calls (unverified) | Less code for us, less control | Compare when the time comes |
| Dynamic libraries ([`libloading`](https://crates.io/crates/libloading), [`stabby`](https://crates.io/crates/stabby)) | None. A plugin crash ends the program | Native | A build per system, and trust in every author | Skip. `abi_stable` has had no release since 2023 |
| Embedded script language ([`mlua`](https://crates.io/crates/mlua), [`rhai`](https://crates.io/crates/rhai)) | Partial | Fine | A public API over the whole program | Skip until users ask |

Command line sketch:

```text
fastmedia <file|folder|url|->             open, list from stdin
fastmedia thumb IN OUT --size 512
fastmedia convert IN... --to jpg --quality 90 --long-side 2048 --strip location --out DIR
fastmedia info IN --json
fastmedia rename DIR --pattern "{taken:%Y%m%d}_{n:4}" --dry-run
```

Use [`clap`](https://crates.io/crates/clap) 4.6.10 only in the headless path, and keep a tiny parser in front for plain file opens, so start time does not suffer. On Windows, a program built for windows has no console, so ship a small `fastmedia-cli.exe` beside the main one. Headless mode must not create a window or touch the GPU, which lets it run on servers and in CI.

A WASM decoder interface would need four calls: probe(bytes), info, decode(scale, page) to pixels with a colour profile, and thumbnail. If the decoder worker process planned in 01 speaks the same four calls, WASM is one more backend later. Decide that shape early.

## 12. Order and dependencies

1. MVP: file operation module with journal, `Trash` trait, mark, lossless rotate, in-folder filter, frame step. Create both databases with a version number and migrations now, even with few tables.
2. v1, first half: stars, labels, pick and reject, culling mode, pairing, quick folders, compare, archives.
3. v1, second half: XMP read, then XMP write behind the question, background EXIF reader, search across places, crop and adjust, batch rename and convert, headless commands, player extras.
4. Later: keywords and collections, duplicates, storage analyser, annotations, clip export, map, transfer queue, comic shelf, PDF, casting, WASM.

XMP writing needs a corpus test before release: at least 200 files from different cameras, phones and editors. After writing, image bytes must be identical, ExifTool must report no new warnings, and Lightroom, Bridge, digiKam and XnView MP must show the same stars and labels. I could not find published interoperability tests, so this has to be done by hand.

## 13. What to leave out

- Music library, EPUB reader, code viewer, online posters
- Import into a private library, face recognition, automatic picks
- Red eye, clone, heal, layers, effects
- Screen capture and scanner import
- Dynamic library plugins and an embedded script language
- Folder sync and archive creation
- Similar video search

## 14. Decisions needed

1. Metadata default: catalogue only with one question at the first rating (recommended), or write XMP from the start.
2. Is a C++ dependency (`xmp_toolkit`) acceptable for embedded XMP, or should writing wait for a pure Rust route?
3. Do rotate keys change the orientation value or the pixels?
4. "Tagged" in the UI spec means marked. Keywords are also called tags everywhere else. Rename one of them. I suggest Mark and Keywords.
5. Digits mean fit modes in the viewer. Is a separate culling mode acceptable, or should digits rate all the time?
6. Project licence, again: it decides which RAR crate can ship and whether GPL metadata tools can be used.
7. How close to Wharf should FastMedia get? The storage analyser, transfer queue, comic shelf, shows, PDF and EPUB are there. This file keeps the first four as Later items, PDF as an option, and drops EPUB.
8. Which map tile provider, if any.
9. Register an OpenSubtitles application key for the project, yes or no.

## 15. Not verified

- Speed and size figures marked as estimates.
- Whether FastStone writes ratings into files, and Eagle's library layout. Eagle's own pages could not be opened.
- Adobe help pages refused automated reading, so Lightroom behaviour comes from search extracts and forum threads.
- Output of `libjpeg-turbo-rs`, `unrar-rs`, `rarchive` and `gufo-xmp`. All are young, and none were run.
- Which audio and visualiser filters exist in an LGPL build of libmpv.
- Undo from the trash on macOS.
- Reddit opinion on culling and batch tools, as in 01.
