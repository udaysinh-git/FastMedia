# 14: Thumbnails from the cache to the screen

How FastMedia can show every cell of a folder as soon as the folder opens. This covers the store on disk, the scheduling, the GPU path, the layout and what the user perceives. How one thumbnail is made from a file, and how a server sends one, belong to the two studies written beside this one.

It comes from reading the source and from public documents. Nothing was built or run. Numbers marked (est.) are estimates from the code and from published throughput, and batch T0 exists to replace them with measurements. Claims marked (unverified) could not be confirmed.

Sizes: S is about an hour for a developer agent, M a session, L several sessions.

## 1. Folder open today

### Reference case

- 8 core laptop, 16 logical processors, NVMe disk, integrated GPU, Windows 11 with Defender on, 1920 x 1080 at 60 Hz.
- A folder of 1,000 JPEG pictures of 24 megapixels and 12 MB, 3:2.
- Cells of 160 points, the default. At 100% scale about 54 cells are visible and each uses the 256 texel bucket. At 150% about 24 are visible, also in the 256 bucket. At 200% the cell is 320 pixels wide, so it uses the 512 bucket and the 640 tier on disk.
- `general_threads` in `fm-engine/src/engine.rs` gives half the logical processors less one, between 2 and 6: 6 threads here, 3 on a machine with 8 logical processors.

### Steps before the first cell

| Step | Thread | What happens | Cost |
| --- | --- | --- | --- |
| 1 | Interface | Double click, `browse.open`, `Request::OpenFolder`, `send_open`. The command goes to the engine at the end of the turn | Under 1 ms (est.) |
| 2 | Scheduler | `open_folder` adds a set. A new "listing" thread is started for each folder | 0.1 ms (est.) |
| 3 | Listing | `read_dir` in pages of 128. The first snapshot is published after 256 entries or 10 ms. On Windows sizes and dates come with the names | 1 to 10 ms (est.) |
| 4 | Scheduler | `SetOpened` goes into the outbox, one wake | 0.1 ms (est.) |
| 5 | Interface | `BrowserState::opened` clears `shapes` and resets the grid. The old set is closed, which forgets every known thumbnail of it | |
| 6 | Interface | The frame waits for the swapchain (vsync, latency 1). After a wait of 2 ms or more it is held and redrawn once more | 0 to 17 ms |
| 7 | Interface | egui pass, plates of 3:2 with an icon, present | 2 to 4 ms (est.) |
| 8 | Interface | `send_demand` runs after the present. This is the first time the engine hears which cells are visible | |

The engine starts its first thumbnail only after a complete frame of plates has been presented. That costs one refresh in every case, warm or cold.

### Steps for each cell, warm (everything is in the store)

| Step | Thread | What happens | Copies of the pixels | Cost each |
| --- | --- | --- | --- | --- |
| 9 | Scheduler | `schedule_thumbs` rebuilds the wanted list (three screens), finds one free slot, sends one job through a channel | | 0.05 ms (est.) |
| 10 | Worker | `FileThumbs::get`: open, `metadata`, read, close, one more open to set the date once a day | File to `Vec`, then `drain` moves it by 12 bytes | 0.05 to 0.3 ms with a warm file cache, more after boot (est.) |
| 11 | Worker | `unpack_thumb`: QOI of 320 x 213 to RGBA | 2 | 0.3 ms (QOI's own benchmark: 226 megapixels per second on an i7-6700K [1]) |
| 12 | Worker | `shrink_thumb` from 320 to 256: decode to linear floats, Lanczos, encode to sRGB | 3 | 1 ms (est.) |
| 13 | Worker | `Prepared::write` premultiplies into the lease | 4 | 0.1 ms (est.) |
| 14 | Worker | `Padded::new` adds edges, `halve` builds the half size with `powf` for each channel | 5, 6 | 0.5 ms (est.) |
| 15 | Worker | `Thumbs::insert`, wake. `ThumbDone` goes to the scheduler, the worker sleeps until the next job arrives | | 0.05 ms (est.) |
| 16 | Interface | `record`: two `write_texture` calls for each thumbnail, at most 4 MiB for each frame | 7, then the GPU copy | 19 thumbnails of 256 x 171 for each frame |
| 17 | Interface | The frame that copies has already been laid out, so `thumb_size` returned nothing. It sets `Dirty::BROWSER`, and the next frame draws the picture | | One refresh |

Sum for 54 cells: about 20 ms of work on 6 threads, then 3 frames of copies and 1 frame of delay. Click to last visible cell is about 90 to 130 ms (est.). At 200% scale one thumbnail of 512 x 341 with its half size is 873 KB, so 5 go up in a frame and 54 cells need 11 frames, 180 ms for the copies alone.

### Steps for each cell, cold (no thumbnail yet)

| Step | What happens | Cost each |
| --- | --- | --- |
| 10b | The store is asked and has nothing: one failed open | 0.03 ms (est.) |
| 11b | The picture is opened and read whole, up to 200 MB (bug 183) | 4 ms from NVMe, 25 ms from SATA (est.) |
| 12b | The small picture in the EXIF block is usually 160 x 120. It is refused, because the default bucket asks for 256 | |
| 13b | Reduced decode to at least 640 pixels, resize to 320, conversion to sRGB | 80 to 90 ms (01 section 2.2 budgets 90 ms for 2/8) |
| 14b | QOI is encoded, a `.part` file is created, written and renamed, before the upload starts | 1 to 3 ms with Defender (est.) |
| 15b | The first `put` of a run walks the whole store folder to count its bytes, under a lock that all writers need | 10,000 files in 256 folders: 20 to 100 ms once (est.) |
| 16b | Steps 12 to 17 of the warm path | |

54 cells need 9 rounds of about 100 ms: the first sharp cell comes at about 130 ms and the last at about 1 s (est.).

### Where the time goes, and defects found on the way

1. Nothing starts before the first frame has been presented (step 8). One refresh.
2. The copy limit of 4 MiB is the slowest part of a warm open. It counts bytes, although the GPU can take ten times that in a frame.
3. A copied thumbnail is drawn one frame later than it could be. The browser layer is also painted twice for each batch: once with the old list because `thumb_revision` changed, once with the new one.
4. One file for each thumbnail, so 54 opens that the virus scanner sees. A key is a hash, so files of one folder lie in 256 subfolders in random order.
5. Each hit is decoded, resized, premultiplied and halved, although the result is the same every time.
6. `ItemDetails.dimensions` is never filled (`fm-engine/src/details.rs` is empty) and `StoredThumb::full_size` never reaches the interface. Every picture that is not 3:2 changes its shape when its thumbnail arrives, also on the tenth visit (bug 195).
7. Closing a set forgets what is known, and `opened` clears `shapes`. Going back to a folder shows plates and jumps, although the textures may still be on the GPU. The check for a resident texture runs inside a worker job, and only for pictures.
8. `browser::demand` always sends `Nav::default()`. The engine never learns that the list moves, in which direction or how fast. In a fling, each row that passes starts jobs that are cancelled a moment later.
9. A cancelled full decode is thrown away, however far it was.
10. At 200% scale the budget of 64 to 128 MB holds 48 to 96 thumbnails of 512, less than two screens of 54 (bug 186). Scrolling back shows plates.
11. Worker threads run at normal priority. 01 section 4.5 asks for below normal, and no code sets it.
12. `storage.thumbnails_mb` is read from the settings and used nowhere. The limit is always 1 GiB.
13. The file watcher (`fm-vfs/src/watch.rs`) is a stub, so nothing can keep a cache current.
14. Folder tiles and films share 2 slots. A screen of 54 folder tiles with four pictures each needs up to 216 thumbnails, made two at a time.

## 2. What others do

### Storage

| Program | Layout | Notes |
| --- | --- | --- |
| Windows Explorer | One `thumbcache_*.db` for each size and one index file | Entries are found by an identifier without a path [2]. Small sizes are BMP, larger ones JPEG or PNG according to one forensic guide (unverified) |
| macOS Quick Look | `thumbnails.data`, one file with raw bitmaps, and `index.sqlite` with offset and length | Raw pixels need no decode [3]. It also kept pictures of encrypted disks, which became a security story [4] |
| digiKam | PGF wavelet blobs in `thumbnails-digikam.db` | Chosen for size against quality [5] |
| XnView MP | A thumbnail database with a limit and an Optimize button | Its wiki says display slows visibly once the file is large (search extract, the page has moved) |
| FastStone | A database, with a new engine and a pre-scan of folders since 7.6 | Release notes, through a search extract |
| Eagle | One folder for each item with an optional `_thumbnail.png` | Thumbnails are kept in the library so that sync does not rebuild them [6]. The layout comes from a third party |
| Lightroom Classic | A preview folder beside the catalogue, made at import. "Minimal" uses the small JPEG of the camera, "Standard" renders | [7] |
| darktable | Memory cache as a hash table with least recently used eviction, embedded pictures on the first visit | Lookup went from O(log n) to O(1) [8] |
| Immich | ThumbHash placeholders in a timeline by month | [9], read through a summary site |
| Google Photos web | Tiny pictures of about 889 bytes against 71 KB, up to five screens ahead, section heights known from counts | Read through a third party summary [10], as the original refused the fetch |
| rosier (Rust) | Unknown | Claims 0.23 s from launch to the first screen of 20,000 pictures on the first run and 0.11 s later, on a Ryzen AI Max+ 395 with 30 cells [11]. The best published figure found, and a target to beat |

### One file, SQLite, LMDB or a pack

- SQLite's own test on Windows 10 reads blobs of about 10 KB five times faster than files with plain SQL and over ten times faster with memory mapping and `sqlite3_blob_read`. It tells testers to turn the virus scanner off, because it slows direct writes by an order of magnitude [12].
- One posted measurement of `CreateFile` and `CloseHandle` on NTFS gives 273 ms for 10,000 pairs, 27 microseconds each, on one file that stays warm [13]. Different files with a scanner cost more. No reliable number was found, so T0 measures it.
- 01 section 6.1 keys the table by a hash in a `WITHOUT ROWID` tree. That spreads the thumbnails of one folder over the whole database file, so a folder of 1,000 is 1,000 random reads. It also needs vacuum to give space back.
- LMDB reads without a copy, but values above a page go to overflow pages, the size of the map must be chosen ahead, and page faults would land on whichever thread touches the data. Its lists hold recent reports of trouble with large values on Windows [14].
- A pack for each folder makes the question "what is in this folder" one read. Eviction deletes files. Damage loses one folder.

Recommendation: a pack for each folder, written by us, about 600 lines. SQLite stays right for the catalogue. If two sessions pass without a stable pack, the fallback is SQLite with the key `(folder_id, item_id)`, so that a folder is one range.

### Pixel format

Sizes for a 3:2 picture. The 320 column is 320 x 213 and the 512 column 512 x 341. Work is for 100 thumbnails of 320, all of it on one core, and all of it (est.) unless a source is named.

| Format | 320 | 512 | Read at 3 GB/s | Decode, one core | To the GPU |
| --- | --- | --- | --- | --- | --- |
| Raw RGBA | 273 KB | 699 KB | 9 ms | 0 | 27 MB |
| LZ4 of raw | 150 to 200 KB | 400 to 500 KB | 6 ms | 5 ms (5,060 MB/s [15]) | 27 MB |
| zstd level 1 of raw | 120 to 160 KB | 300 to 420 KB | 5 ms | 17 ms (1,570 MB/s [15]) | 27 MB |
| QOI, today | 100 KB (bug 181) | 250 KB | 3 ms | 30 ms (226 megapixels per second [1]) and 100 ms for resize and halving | 22 MB at 256 with its half |
| JPEG, quality 85 | 20 KB (01 section 6.1) | 45 KB | 1 ms | 30 to 45 ms | 27 MB |
| WebP, lossy | 14 KB | 32 KB | under 1 ms | 80 to 120 ms | 27 MB |
| AVIF or JPEG XL | 10 KB | 22 KB | under 1 ms | 150 ms and more | 27 MB |
| BC1 | 35 KB | 88 KB | 1 ms | 0 | 3.5 MB |
| BC7 | 69 KB | 176 KB | 2.3 ms | 0 | 6.9 MB |

Facts about block compression:

- BC1 has 4 bits and BC7 8 bits for each pixel, in blocks of 4 x 4 pixels.
- Quality: a published set of pictures averages 36.9 dB in BC1, and BC7 with mode 6 alone is above BC1 [16]. BC7 encoders at 10 to 20 megapixels per second pass 45 dB [17]. The author of bc7enc warns that encoders with mode 6 alone show block edges [18], so quality is checked on skies and gradients before the choice is final.
- Encoding speed on one thread of an i7-1185G7 with etcpak: BC1 2,969, BC7 7.8, ETC2 238 megapixels per second [19]. A 320 x 213 thumbnail in BC7 at that speed takes 9 ms, a tenth of the decode it follows. `ultrafast` in bc7e uses mode 6 alone for opaque blocks [20] and should need 1 to 2 ms (est.).
- Support in wgpu 30: `TEXTURE_COMPRESSION_BC` covers desktops, and on Apple mobile chips all of Apple9 and some of Apple7 and Apple8 [21]. The guaranteed uses are copy and sampling, which is all we need. `fm-gpu/src/context.rs` already asks for the feature when the adapter has it. Every Mac with Apple silicon is expected to have it (unverified for the M1), so it is tested at run time.
- Missing on some ARM boards, some virtual machines and possibly software adapters. There the same blocks are decoded on a worker with `bcdec_rs`, a pure Rust port [22], and go to RGBA pages.
- Encoders for Rust: `intel_tex_2` wraps Intel's kernels under MIT or Apache [23], with prebuilt libraries whose platforms need checking. `block_compression` 0.9.1 is MIT and runs as a compute shader, but wants wgpu 29 while we use 30 [24]. An encoder of our own for mode 6 with a fallback to mode 1 is about 400 lines and adds no native code.

Recommendation: BC7, stored ready to copy. The second format, for adapters without BC, is the same file decoded to RGBA in main memory. One cache then serves all machines, and a disk moved between computers stays valid. BC1 is used for the tiny pictures, where its faults cannot be seen.

ASTC and ETC2 are left out. ASTC 4x4 encodes at 2 to 8 megapixels per second for similar quality [17], and the only desktop chips that would need it have BC too.

### Tiny pictures

BlurHash and ThumbHash take about 25 bytes and need a decode to pixels on the CPU. ThumbHash also stores the aspect ratio [25]. A 32 x 32 picture in BC1 takes 512 bytes, needs no decode, and shows what the picture is about. 10,000 of them are 5 MB, which is one read of about 2 ms from NVMe (est.) and half a frame of copies. The picture is squeezed into the square, and the true aspect ratio from the index stretches it back.

### GPU upload

- `Queue::write_texture` in wgpu creates a new staging buffer in each call, and it clears the whole layer first when the copy covers only a part of a layer that was never written [26]. FastMedia pages are `edge` x `edge` and most pictures are not square, so the first use of nearly every layer and level pays for a clear.
- Mozilla measured that buffers created for each write cost Firefox a large part of a frame in some programs, and wants a pool [27].
- WebRender batches small texture uploads. On Windows with Intel chips its developers found many small copies slow, and draws from one staging texture into the cache much faster [28]. No numbers are given there. T0 has to show whether 54 copies from one buffer on Direct3D 12 have the same problem. The drawing path cannot fill BC textures, so BC7 relies on copies being cheap.
- `StagingBelt` in wgpu exists for "very many small pieces of data" and its slices can be copied into textures [29]. The pool in `fm-gpu/src/staging.rs` already owns mapped buffers of 8 MiB that can be shared (bug 111).
- Rows in a buffer copy have to begin at multiples of 256 bytes. A row of BC7 blocks for 320 pixels is 1,280 bytes, exactly five times that. A row for 160 pixels is 640 bytes and is padded to 768.

### Perceived speed

- Right colour and right shape at once matter more than sharpness. Google Photos draws its tiny pictures without smoothing and fades the real one in over 100 ms [10].
- 07 lists "thumbnails arriving" under never animated, and that rule stays. The tiny picture has the same colours and the same edges, so the change reads as focus. A fade would also keep the GPU awake for 5 to 10 more frames for each batch.
- What makes a grid feel slow: cells that change shape, icons that flash for one frame before the picture, a wave of cells in random order, blank cells on the way back, a spinner, text that moves.
- Fill order: the centre row first, then outward, and cells of one row together. If all visible cells can be ready within one refresh, wait for them and show them together.
- An icon plate is drawn only after 150 ms without any picture. Until then the cell has the plain plate colour, or the average colour when the index has it.

## 3. Target design

### Data flow

```text
click on a folder (or pointer press, or 80 ms of hover)
  |
  +-> IO thread A: read_dir ---------------------------+
  |                                                    v
  +-> IO thread B: pack index + tiny pictures      compare names, sizes, dates
        |  one open and one read each                  |
        v                                              v
      known set: names, order, shapes, tiny ------> corrected set
        |                                              |
        v                                              v
      frame 1: right shapes, tiny pictures        missing or changed cells
        |                                              |
        +-> level file: one or two reads for           +-> header reads (8 threads)
        |   the visible cells, then the whole          |     size, embedded picture
        |   folder                                     +-> decode threads
        v                                              |     sharp picture
      shared staging buffer (one copy)                 v
        |                                          BC7 encode, upload, then append to the pack
        v
      frame 2: one command encoder, copies into array pages, drawn in the same frame
```

### On disk

A folder of the user has one directory in the cache, `thumbs/<2 hex>/<hash of volume and path>/`:

| File | Content | Per picture | 1,000 pictures |
| --- | --- | --- | --- |
| `index` | Header with format version, volume and path. Then records of a fixed 64 bytes, and the names after them in a second area `names` | 64 bytes and the name | 0.1 MB |
| `tiny` | BC1, 32 x 32, at `slot * 512` | 512 bytes | 0.5 MB |
| `160` | BC7, long edge 160, appended | 17 KB | 17 MB |
| `320` | BC7, long edge 320, appended | 69 KB | 69 MB |
| `640` | BC7, long edge 640, appended, only when a cell asks for it | 274 KB | 274 MB |

A record holds the hash of the name, size, date or ETag, kind, full width and height after the turn, length of a film, average colour, the offset and pixel size at each level, origin (embedded, decoded, server, system), version of the maker, the reason of a failure, and a checksum.

Rules:

- Data goes in first, the record after it. A record with a wrong checksum or an offset beyond the end is ignored. A new record for the same name wins. When more than 30% of a level file is dead, an idle thread writes it anew in the order of names, so that one screen is one sequential read.
- One process writes. A second one takes no lock and reads only.
- No memory mapping. Plain reads on IO threads into our own buffers keep page faults away from the interface thread, and the pages end up in the file cache of the system anyway.
- Levels equal texture sizes. 160 points at 100% use level 160, at 125% to 200% level 320. The picture is never resized after the cache. The shader reduces by less than two, so the pages need no mips.
- The 160 and 320 levels are made together from one decode. 640 comes only for large cells.
- Handles of the last 64 packs stay open, because a scanner may look at a file that has changed when it is opened next.
- Eviction works on the packs with the oldest day of use: first their `640`, then `320`, then `160`. `index` and `tiny` go last and count less than 1% of the space. A running total is kept in one small file, so the store is never walked at start.
- Search results and "with subfolders" open several packs. Files that were opened as a loose selection use the pack of their own folder.
- A rename or move inside FastMedia moves the record or the pack. A rename outside makes thumbnails again, unless the file identifier of NTFS or the inode matches, which is a later addition.
- Folder tiles are stored as records of the parent folder, composed once, with the date of the subfolder.
- Folders on a server use the same layout with the place as volume. The saved index also gives an offline listing (bug 278).

Space: 86 KB for each picture at two levels, about what QOI takes today for one. 4 GB hold 46,000 pictures at both levels or 230,000 at level 160.

### When a folder opens

1. The command carries the layout that the interface expects: number of visible cells, level, first index. The engine needs no frame to know what to load.
2. Listing, index, tiny pictures and the level file are read at the same time on IO threads.
3. The index gives a snapshot through `ListRequest::known`, which the lister already supports. The grid shows it at once. The listing then adds, removes or marks changes, with no movement when nothing has changed. If the saved view has another sort order, the snapshot is sorted before it is shown.
4. If the listing is faster than the index, the listing wins and the index fills in shapes.
5. The visible cells are copied first. Then all of level 160 of the folder is loaded, up to 1,500 pictures around the viewport: 25.6 MB of texture memory for 1,000 pictures. After that scrolling through the folder needs no disk.
6. For 100,000 items the index is about 10 MB and is read whole. The tiny pictures are read for ten screens around the viewport.

### Scheduling

- Two classes of work. Reads from a pack cost microseconds, are batched by position in the file (gaps under 64 KB are read through) and are never skipped. Work that opens the user's file is expensive and follows the rules below.
- Order: visible cells by distance from the centre row, then one screen ahead in the direction of travel, then one behind, then the rest of the folder outward.
- The interface sends the direction and speed of the list. Over two screens for each second, no file is opened for cells that leave within 100 ms. For a wheel or a touchpad the place of rest is estimated as `scroll + speed * 0.1 s`, and cells there come first. While the scroll bar is dragged only tiny pictures and pack reads run, and files are opened after 80 ms at rest.
- Two passes over a cold screen: first the header of every visible cell, with its size and embedded picture, then the sharp decode. An embedded picture smaller than the level is shown and later replaced, as 01 section 6.1 wants.
- A decode that is past half its work when its cell leaves is finished and stored.
- Threads: up to 8 for IO on a solid state disk, 2 on a spinning one or a network share. Decode threads: logical processors less 2, between 2 and 12, while the browser is in front. General minus one while the viewer is in front. All of them below normal priority. The focus thread stays at normal priority and has its own slot, so an opened picture never waits.
- A free worker takes the next job from a shared list ordered by the scheduler. It does not go to sleep between two jobs.
- One wake for each frame. A worker that finishes during a frame adds to the list for the next one.
- Work ahead stops while a film plays, while the memory is short, and on battery if the setting says so.

### GPU path

- Pages are 2D arrays of BC7 with one level: 256 layers of 160, 64 of 320 or 16 of 640. Each page is 6.5 MB.
- 128 MB hold 1,310 thumbnails of 320, where today it holds 384 of 256 or 96 of 512.
- Tiny pictures live in one 2048 x 2048 BC1 texture of 2 MB, 4,096 tiles. A second one is added for very large windows.
- A worker copies blocks into a shared mapped buffer. The interface thread records one `copy_buffer_to_texture` for each picture in one encoder and submits once.
- The first picture in a new layer writes all blocks of the layer: a worker repeats the last row and column up to the edge. This keeps wgpu from clearing the layer in a separate step, and costs half as many bytes again for 3:2. Later pictures in the same layer write only their own blocks and one row and column of edge.
- Limit for each frame: 32 MiB in the first 200 ms after a folder opens, 8 MiB while the list moves, or 1 ms of recording time, whichever comes first. The limit adapts: when a frame with copies misses its refresh, it is halved, and it grows again after 30 good frames.
- Copies are recorded before the layout of the frame, so the cells drawn in a frame include what was copied in it.
- Drawing stays instanced, one draw for each page and one for the tiny pictures: 500 cells are 2 to 9 draws. Bindless arrays would give a single draw and are not worth a second code path.
- A cell draws the best level that is resident: exact, larger, smaller, tiny, average colour, plate. A change of cell size therefore never blanks (bug 187).
- Eviction removes what is farthest from every viewport first. The last three folders keep their textures while there is room, so Back is complete in its first frame.

### Layout

The cells are already squares of a fixed size, so nothing moves the scroll position. What jumps is the frame inside the cell. Shapes come from the index on a known folder, and from the header read on a new one. Until the header is known, a cell shows a plate over the 3:2 area, and the frame takes its shape together with the first picture, once. Virtual scrolling is arithmetic already (`GridLayout::visible`), so 100,000 items cost what 60 do. The cost of a frame is captions in egui and tessellation, which T0 measures.

### Thumbnails before the user asks

- Always, at no visible cost: the rest of the folder that is open, then the first screen of each subfolder on screen. A pointer press or 80 ms of hover on a folder reads its index, tiny pictures and first screen of level 160 into memory.
- In the background, when the setting is on: siblings of the open folder, pinned places, folders opened in the last 30 days, and places the user has added. Newest folders first.
- Conditions: on mains power, no input for 5 s, no film playing, no full screen program, less than 20% load from others. One thread, two after 60 s of rest. On Windows it runs in background mode, because Microsoft says that a low CPU priority is insufficient for work that uses the disk [30].
- It makes the levels that the present cell size and screen scale need, so usually tiny and 160, or tiny, 160 and 320 on a scaled screen.
- Cost (est.): 100,000 pictures at 100 ms are 2.8 hours of one core and 1.8 GB without level 320, 8.7 GB with it. The size limit applies, and the background work stops at 80% of it, so it never pushes out what was really used.
- Never touched: cloud files that are only placeholders, servers unless the user adds them, removable disks, private folders. Encrypted containers count as removable. Quick Look shows why: its cache kept readable pictures of encrypted disks [4].
- `ReadDirectoryChangesW`, FSEvents or inotify watch the open folder and the added places. A change marks the record, and the next idle moment makes it again.
- Others: Lightroom builds at import, Eagle at import, FastStone has a pre-scan as an option. Explorer makes them on view (unverified). None of them asks on the first run, and FastMedia should not either.

## 4. Changes, ranked

| # | Change | Where | Expected gain | Risk | Size |
| --- | --- | --- | --- | --- | --- |
| 1 | BC7 pack for each folder, read by range, no decode and no resize | `fm-cache/src/pack/*`, `fm-engine/src/thumbs/job.rs`, `fm-gpu/src/budget.rs` | Warm work for 54 cells from about 110 ms of processor time and 54 opens to 2 ms and 3 opens (est.) | Quality of BC7 on gradients, format mistakes | L |
| 2 | Index with shapes and tiny pictures, shown before the listing ends | `fm-cache/src/pack/index.rs`, `fm-engine/src/core/sets.rs`, `fm-scene/src/thumbs.rs` | Every cell has its content in the first frame of a known folder, for 10,000 items too | Old index shown for a moment when files were changed outside | M |
| 3 | Header pass before the sharp pass, showing the embedded picture | `fm-engine/src/thumbs/mod.rs`, `job.rs` | A folder never seen fills in 100 to 150 ms where it needs 1 s today (est.), for files that carry a small picture | Black bars in embedded pictures, cropped as 01 section 4.3 says | M |
| 4 | Copy limit by time and state in place of 4 MiB | `fm-gpu/src/budget.rs` | 2 frames less for 54 cells, 9 less at 200% | A slow GPU could miss frames, hence the adaptive rule | S |
| 5 | Record copies before the layout | `fm-shell/src/frame.rs` | One refresh for each batch, 17 ms at 60 Hz, and half the paints | Low | S |
| 6 | First demand travels with the open command | `fm-engine/src/core/sets.rs`, `message.rs`, `fm-shell/src/event_loop.rs` | One refresh | Wrong guess loads a few extra | S |
| 7 | More decode threads, IO threads apart, no sleep between jobs | `fm-engine/src/runtime.rs`, `engine.rs` | 6 to 12 threads: 1.4 to 1.7 times on a cold folder with 8 real cores (est.) | Heat and memory, kept by `DecodeBudget` | M |
| 8 | Keep textures, shapes and states of the last three folders | `fm-engine/src/thumbs/mod.rs`, `fm-shell/src/browser/mod.rs` | Back is complete in one frame | Memory, inside the present budget | S |
| 9 | Real direction and speed in the demand, place of rest first | `fm-shell/src/browser/mod.rs`, `fm-ui/src/grid/*`, `fm-engine/src/thumbs/mod.rs` | After a fling the screen fills in one pass. No decode is wasted on rows that flew past | Low | M |
| 10 | Background index, watcher, press and hover | `fm-engine/src/ahead.rs`, `fm-vfs/src/watch.rs`, `fm-platform/src/power/*` | Turns most first visits into warm ones | Battery and disk use, covered by the rules above | L |
| 11 | One staging buffer for many thumbnails | `fm-gpu/src/staging.rs`, `budget.rs` | 108 buffer creations less for each screen (est. 2 to 5 ms of interface time) | Low | S |
| 12 | Upload before the store is written, append in batches | `fm-engine/src/thumbs/job.rs` | 1 to 3 ms for each cold cell, and no walk through the store | A crash loses the last batch | S |
| 13 | Use `storage.thumbnails_mb` | `fm-shell/src/event_loop.rs`, `fm-engine/src/engine.rs` | The setting works | None | S |

If only one session is available, do 4, 5, 6 and 8. Together they take the warm open from about 110 ms to about 55 ms (est.) with the present store.

## 5. Target numbers

Reference case of section 1. Times run from the release of the button to the present of the frame, at the 95th percentile, with the program running. "Something" means the tiny picture or the embedded picture in the right shape. A plate does not count.

| Case | Today (est.) | Target |
| --- | --- | --- |
| Warm, every visible cell shows something | 90 to 130 ms | 33 ms, two refreshes |
| Warm, every visible cell sharp | 90 to 130 ms, 250 ms at 200% scale | 50 ms at every scale |
| Warm, first open after a restart of the computer | not known | 80 ms something, 120 ms sharp |
| Warm, all 1,000 pictures of the folder on the GPU at level 160 | never | 250 ms |
| Back to the folder before | 60 to 100 ms with plates and jumps | 17 ms, complete |
| Never seen, right after the click | 17 to 33 ms, plates | 17 to 33 ms, plates with names |
| Never seen, every visible cell shows something, files with an embedded picture | 1 s | 150 ms |
| Never seen, every visible cell sharp, 24 megapixel JPEG | 1 s | 600 ms, less with a faster decoder from the study beside this one |
| Never seen, folder of 1,000 complete | only when scrolled | 12 s in the background |
| 10,000 items, warm, every visible cell shows something | 100 to 150 ms | 40 ms |
| Scroll through 100,000 items at 60 Hz | not measured | No frame later than 1.5 refreshes in 99% of frames, interface work under 4 ms (B3 in 02) |
| Scroll back over the last 1,000 cells | plates after 384 cells, 96 at 200% | No cell without a sharp picture |
| Opened picture while thumbnails are made | not measured | At most 5 ms slower than with an idle grid |

60 Hz sets the floor: one refresh to react and one to show. At 120 Hz the first two targets become 17 ms and 33 ms.

Videos follow the same warm numbers, because a stored frame is a record like any other. Cold videos depend on the extractor and on the two slots of today.

## 6. Measuring

### On the owner's machine

`fastmedia --thumb-bench <folder> [--cold] [--json out.json]` opens a real window, opens the folder, waits until every visible cell is sharp, scrolls to the end and back, closes and prints:

```text
open to first cell           ms
open to all cells something  ms
open to all cells sharp      ms
from the cache               n of m
made                         n per second, ms at 50% and 95%
read, decode, encode, copy   ms at 50% and 95% for each
copies per frame             ms at 95%, MB at most
frames                       n, late by half a refresh or more: n
```

`--cold` uses an empty store in a temporary folder. It cannot empty the file cache of the system, so the text says so. Ten runs, the median and the worst are printed.

An overlay in the browser (`F12`, developer setting) shows the same figures live: time of the last folder open, hits, queue length for each class, copies in this frame, late frames, texture memory.

Both read from one ring of 4,096 events in `fm-core/src/trace.rs`: item, stage, thread, start, end. The ring costs one atomic addition for each event and stays on in release builds. The same events can be written as a Chrome trace file.

### In CI

- The run on Windows uses the software adapter, so times of the GPU mean nothing there. Counts do: file opens for each warm screen (at most 4), decodes for each warm screen (0), wakes of the interface for each frame (at most 1), egui passes from open to all sharp (at most 4), layers that were cleared by wgpu (0).
- `criterion` for pure work: pack open with 10,000 records under 5 ms, read of 54 thumbnails under 3 ms, BC7 encode of 320 x 213 under 3 ms. A change of more than 20% fails the nightly run, after three repeats.
- BC7 quality: at least 40 dB in luma on average over the corpus and 34 dB for the worst picture, with a synthetic sky and a dark gradient in the set.
- A full `--thumb-bench` runs nightly on a machine with a GPU if one is available. Until then the owner's JSON file from each release is kept in the repository.

## 7. Settings

| Key | Label | Default | Choices | Note |
| --- | --- | --- | --- | --- |
| `browser.thumbs_ahead` | Prepare thumbnails ahead | `near` | Off `off`, The open folder and those around it `near`, Also my places `places` | `off` still prepares the open folder. The page calls the choices Only the open folder, The folders around it too, My places too |
| `browser.thumbs_ahead_folders` | Folders to prepare | empty | List of folders | Shown with `places` |
| `performance.thumbs_ahead_power` | Prepare on | `mains` | Mains power only `mains`, Battery above 50% too `battery` | `performance.battery` from 10 wins when it is on |
| `performance.thumb_threads` | Thumbnails made at the same time | `0`, automatic | 1 to 16 | Advanced |
| `storage.thumbnails_mb` | Space for thumbnails | 4096, at most 5% of the free space | 100 MB to 50 GB, no limit | A value that somebody has chosen is taken as it is |
| `storage.folder` | Folder for the cache | empty | A folder | Planned in 10 |
| `privacy.private_folders` | Private folders | empty | List | Planned in 10. The pack writer has to ask it |

A button "Prepare thumbnails now" in the menu of a folder starts the work for the folder and all below it, with progress in the status bar and a way to stop.

## 8. Build batches

Files in different batches of one wave do not overlap. T0 comes first and is merged before the others start, because it adds the measuring points to files that later batches change.

The two studies beside this one will want `fm-decode/src/jpeg.rs`, `fm-decode/src/thumb.rs`, `fm-video` and `fm-net`. No batch here changes those. `fm-engine/src/thumbs/job.rs` is the meeting point and belongs to T6.

### Wave 1

T0. Measure. Size M.
Files: `fm-core/src/trace.rs`, `fm-shell/src/bench.rs`, `args.rs`, calls in `thumbs/job.rs`, `budget.rs` and `frame.rs`, `fm-bench/benches/thumbs.rs`.

- Two runs of `--thumb-bench` on the same warm folder differ by less than 10% in the median.
- The program without the bench flag is less than 1% slower in the `frame_log` work time.

### Wave 2, all at the same time

T1. Frame and copies. Size M. Changes 4, 5, 11.
Files: `fm-gpu/src/budget.rs`, `staging.rs`, `pool.rs`, `fm-shell/src/frame.rs`.

- A warm screen of 54 cells is copied and drawn within 2 frames of the last decode, at 100% and 200% scale.
- No frame with copies takes more than 4 ms of interface time at the 95th percentile.

T2. The pack. Size L. The store part of changes 1 and 2.
Files: `fm-cache/src/pack/*`, `fm-cache/src/lib.rs`, `fm-bench/benches/pack.rs`.

- Index and tiny pictures of 10,000 records open in under 5 ms, and 54 thumbnails of level 160 are read in under 3 ms, with at most 3 file opens.
- 1,000 interrupted writes leave a pack that opens and has every complete record.

T3. Block compression. Size M.
Files: `fm-decode/src/blocks.rs` with its tests, one line in `lib.rs`.

- A 320 x 213 picture is encoded in under 3 ms on one core, at 40 dB on average.
- Decoding the blocks on the processor for machines without BC takes under 1 ms.

T4. Scheduling. Size M. Changes 6 (engine side), 7, 8, 9.
Files: `fm-engine/src/thumbs/mod.rs`, `core/mod.rs`, `core/sets.rs`, `runtime.rs`, `engine.rs`, `message.rs`, `policy.rs`.

- In the test with a simulated clock, a fling over 5,000 items opens at most 60 files outside of the last screen.
- An opened picture starts within 5 ms while 500 thumbnails wait.

T5. Browser. Size M. Changes 6 (shell side), 8, 9, 13, and the plate rules.
Files: `fm-shell/src/browser/*`, `event_loop.rs`, `fm-ui/src/grid/*`, `fm-core/src/demand.rs`.

- Going back to one of the last three folders shows all cells in the first frame, with 0 changes of shape.
- The first thumbnail job starts before the first frame of the folder is presented.

T4 and T5 share the new fields of `Demand` and `Command::OpenFolder`. T5 adds the types on its first day and T4 builds on them.

### Wave 3

T6. Join them. Size L. Needs T1 to T4.
Files: `thumbs/job.rs`, `thumbs/folder.rs`, `core/sets.rs`, `fm-gpu/src/budget.rs`, `fm-core/src/upload.rs`, `fm-scene/src/thumbs.rs` and its shader. Pack reads, BC7 pages, the tiny texture, the saved index as first snapshot, the header pass, upload before writing. The old store is deleted when the new one works.

- Warm folder of 1,000: something in every visible cell after 33 ms and all sharp after 50 ms, with 0 decodes.
- Folder never seen: something in every visible cell after 150 ms when the files have an embedded picture.

### Wave 4, both at the same time

T7. Ahead of the user. Size L. Change 10. Needs T6.
Files: `fm-engine/src/ahead.rs`, `fm-vfs/src/watch.rs`, `fm-platform/src/power/*`.

- With the program idle on mains power, a sibling folder of 1,000 pictures is ready within 3 minutes. On battery 0 files are read.
- Input during the background work is answered as fast as without it, within 2 ms.

T8. Settings, overlay and guards. Size M.
Files: `fm-config/src/settings.rs`, the settings page, `fm-shell/src/overlay.rs`, `.github/*`.

- A limit of 500 MB is kept within 5% after 20,000 new thumbnails.
- CI fails when a warm screen opens more than 4 files or decodes 1 thumbnail.

## 9. Open questions

1. Is a copy of 54 small BC7 pictures from one buffer cheap on an Intel chip with Direct3D 12? The Firefox finding was made on Direct3D 11. T0 or T1 answers it. If it is slow, pictures of one screen are packed into one large copy for each page.
2. Does Defender scan a growing pack on each open, and how long does that take at 70 MB? If it does, level files are split at 32 MB.
3. Is BC7 with modes 1 and 6 good enough on dark gradients? If not, the encoder runs in a slower mode during idle time and replaces the record.
4. Thumbnails are sRGB (bug 182). A record has room for a colour space, and Display P3 values can be stored in the same blocks later.
5. The pixel copies of a mapped buffer use write combined memory on some adapters. A worker must write it once from start to end and never read it.

## 10. Sources

Read on 2026-12-28.

1. QOI benchmark, i7-6700K, one thread: <https://qoiformat.org/benchmark/>
2. Windows thumbnail cache: <https://en.wikipedia.org/wiki/Windows_thumbnail_cache>, <https://forensics.wiki/windows_thumbcache/> (search extracts)
3. Quick Look cache: <https://security.opentext.com/appDetails/Mac-OS-X-QuickLook-Thumbcache-Parser>, <https://en.wikipedia.org/wiki/Quick_Look> (search extracts)
4. Quick Look and encrypted disks: <https://objective-see.org/blog/blog_0x30.html> (search extract)
5. digiKam on PGF: <https://bugs.kde.org/show_bug.cgi?id=388936>, <https://mail.kde.org/pipermail/digikam-users/2019-April/028647.html> (search extracts)
6. Eagle: <https://docs-en.eagle.cool/article/204-why-do-some-images-generate-extra-thumbnails> (search extract)
7. Lightroom Classic previews: <https://helpx.adobe.com/lightroom/kb/performance-hints.html> (search extract)
8. darktable's cache: <http://www.darktable.org/2011/10/a-new-caching-backend/>
9. Immich timeline: <https://deepwiki.com/immich-app/immich/3.5-timeline-and-asset-display> (search extract)
10. Summary of "Building the Google Photos Web UI": <https://forbsite.blogspot.com/2025/06/google-photos.html>. Original, not read: <https://medium.com/google-design/google-photos-45b714dfbed1>
11. rosier: <https://docs.rs/crate/rosier/0.4.0>
12. SQLite, 35% faster than the filesystem: <https://sqlite.org/fasterthanfs.html>
13. Open and close on NTFS: <https://groups.google.com/g/winfsp/c/9KZUd7Eq3n0> (search extract)
14. LMDB lists: <https://lists.openldap.org/hyperkitty/list/openldap-bugs@openldap.org/thread/4FEFDW7P5PDNIWXTFUXOQ55JAGKNLG7B/> (search extracts)
15. LZ4 and zstd, Core i7-9700K, one thread: <https://github.com/lz4/lz4>
16. BC1 against BC7 with mode 6: <https://richg42.blogspot.com/2018/05/basis-non-rdo-bc7-ispc-opaque-benchmark.html>
17. Texture compression in 2020: <https://aras-p.info/blog/2020/12/08/Texture-Compression-in-2020/>
18. bc7enc: <https://github.com/richgel999/bc7enc> (search extract)
19. etcpak: <https://github.com/wolfpld/etcpak>
20. bc7e: <https://github.com/BinomialLLC/bc7e>
21. wgpu 30 features: <https://docs.rs/wgpu/30.0.0/wgpu/struct.Features.html>
22. bcdec_rs: <https://docs.rs/crate/bcdec_rs/latest> (search extract)
23. intel_tex_2: <https://docs.rs/crate/intel_tex_2/0.3.0> (search extract)
24. block_compression: <https://docs.rs/crate/block_compression/0.9.1/source/Cargo.toml>
25. ThumbHash: <https://github.com/evanw/thumbhash>. The size of 25 bytes comes from ports of it.
26. `write_texture` in wgpu-core 29: <https://raw.githubusercontent.com/gfx-rs/wgpu/v29/wgpu-core/src/device/queue.rs>. Version 30 was not read.
27. Firefox, slow `writeBuffer`: <https://bugzilla.mozilla.org/show_bug.cgi?id=1968102>
28. WebRender on Windows with Intel chips: <https://bugzilla.mozilla.org/show_bug.cgi?id=1681310>
29. StagingBelt: <https://docs.rs/crate/wgpu/29.0.2/source/src/util/belt.rs>
30. Background mode of threads: <https://learn.microsoft.com/en-us/windows/win32/api/processthreadsapi/nf-processthreadsapi-setthreadpriority>

## 11. Measured

`fastmedia --bench-window <folder>` opens a real window, opens the folder with the command that a double click uses, and looks at each frame until every visible cell has its picture. Then it leaves the folder, opens it again and scrolls 180 rows down and up. Cold means an empty store, warm a new process with the store of the cold one. The file cache of the system is not emptied.

### Folders that were read ahead (T7)

`fastmedia --bench-window <folder> --ahead` opens the folder above, waits until the work in the background has ended, and then times the first visit to the folder. Run [52232695000](https://github.com/udaysinh-git/FastMedia/actions/runs/52232695000) on 28 December 2026, median of three passes, 1,000 JPEGs of 2 MP, in milliseconds:

| First visit to a folder of 1,000 pictures | Target | Linux | Windows | macOS |
| --- | --- | --- | --- | --- |
| Every cell shows something | 33 | 179 | 43 | 23 |
| Every cell sharp | 50 | 179 | 43 | 52 |
| The same folder after a restart, sharp | 50 | 202 | 48 | 72 |
| Never seen, sharp | | 658 | 403 | 198 |

| Cost of the 1,000 pictures | Linux | Windows | macOS |
| --- | --- | --- | --- |
| Work of one thread, waits for the disk included | 6.6 s | 8.5 s | 8.1 s |
| Read from the pictures | 749 MB | 749 MB | 749 MB |
| Written to the store, tiny and 160 | 20 MB | 20 MB | 20 MB |

The 50 ms for sharp are met on Windows and missed by 2 ms on macOS, the 33 ms for something are met on macOS and missed by 10 ms on Windows. Something and sharp are the same frame on Windows and Linux, since the folder appears with its stored pictures. Linux waits for its software adapter in the second frame, as below.

What is built:

- The order is the rest of the open folder, the first screen of each folder on screen, all of those, up to 64 folders beside the open one with the newest first, the one above, and with `places` the pinned and recent folders and the added ones with four levels below them. The first three start after half a second without input, the others after 5 s.
- One folder at a time, two after 60 s of rest. Without being opened, a folder gives at most 2,000 files. A round ends after 256 folders or 20,000 files, and another folder has to be opened for the next one.
- A scroll, a click, an opened picture, a film or a file operation cancels the work. It goes on later with the files that the store does not have, which the listing and the index of the store tell without opening a file.
- It pauses on a battery, with less than a sixteenth of the memory free, and stops when the store has 80% of its limit.
- Tiny and the size of the grid are stored, 320 at most.
- Folders on servers are read only when they are added in the settings, and only while a folder of the same server is open. Films and folder tiles on servers are left out.
- `privacy.private_folders`, cloud files that are not on this computer, removable disks, links to folders, and on macOS Desktop, Documents and Downloads are left out unless they are opened or added.
- On Windows and macOS the threads run in the background mode of the system. On Linux they have a nice value of 15, which counts for the processor only.

Not built: the load of other programs and full screen programs are not looked at, a press or a rest of the pointer on a folder loads nothing, there is no button "Prepare thumbnails now", and recent folders have no limit of 30 days.

`bench.yml` fails when the median of a warm open, of a first visit after the work ahead, or of a cold JPEG is above the number in `.github/bench-limits.json`. Those are about twice the medians of this run.

### After T1, T4, T5 and T6

Two runs of `bench.yml` on 28 December 2026, [52217658655](https://github.com/udaysinh-git/FastMedia/actions/runs/52217658655) and [52221414038](https://github.com/udaysinh-git/FastMedia/actions/runs/52221414038), on the same runners and with the same window. Each run gives the median of three passes, and the table has both, in milliseconds. Before stands for the range of the four runs below. The generated files of 24 MP have the 160 x 120 preview that cameras write, those of 2 MP have none.

| Case | Target | Linux, before | Linux | Windows, before | Windows | macOS, before | macOS |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Warm, every cell shows something, 1,000 JPEGs of 2 MP | 33 | 182 to 273 | 196, 236 | 106 to 309 | 36, 59 | 52 to 62 | 22, 29 |
| Warm, every cell sharp, same folder | 50 | 182 to 273 | 196, 236 | 106 to 309 | 36, 59 | 52 to 62 | 37, 40 |
| Warm, every cell sharp, 60 JPEGs of 24 MP | 50 | 185 to 315 | 196, 240 | 300 | 41, 58 | 53 to 81 | 27, 33 |
| Back to the folder before, 2 MP, something | 17 | 143 to 226 | 13, 16 | 55 to 118 | 31, 36 | 31 to 38 | 8, 9 |
| Back to the folder before, 2 MP, sharp | 17 | 143 to 226 | 13, 16 | 55 to 118 | 31, 36 | 31 to 38 | 31, 36 |
| Never seen, plates, 2 MP | 17 to 33 | 20 to 24 | 29, 36 | 41 to 61 | 39, 69 | 19 to 31 | 15, 51 |
| Never seen, every cell shows something, 24 MP | 150 | 2,200 to 3,400 | 446, 514 | 1,700 | 75, 137 | 1,100 to 1,300 | 77, 80 |
| Never seen, every cell sharp, 24 MP | 600 | 2,200 to 3,400 | 446, 514 | 1,700 | 75, 137 | 1,100 to 1,300 | 77, 80 |
| Never seen, every cell sharp, 2 MP | | 1,000 to 1,500 | 1,060, 1,271 | 600 to 900 | 365, 582 | 400 to 500 | 358, 365 |

What is met:

- macOS: something and sharp in a folder that was open before, and both numbers for a folder of 24 MP that was never seen. Going back shows something in time, and all is sharp after 31 to 36 ms where 17 were wanted.
- Windows: both numbers for a folder that was never seen. Sharp in a warm folder was met in one run of two. Something in a warm folder missed its 33 ms by 3 ms in the better run, and going back takes one frame on a runner that shows about 30 a second.
- Linux: going back, and sharp in a folder that was never seen. The warm open and the 150 ms are missed by far.
- Plates of a new folder were later than 33 ms in both runs on Windows and in one of two on Linux and macOS.

On Linux a warm open is two frames. The program spends 7 ms on the second one, from the copies to the submit, and then the present waits about 180 ms for the software adapter. The bench now writes down the steps of its slowest frame, which shows this. It happens once or twice in each pass and not again for the same pictures. The cause inside of the adapter is not known. A test that drew one thumbnail with the same adapter did not show it. Whether a Linux computer with a GPU reaches the targets has to be measured on one.

In cells of 160 texels, which is what the window of the bench has, the preview of a camera has all the texels that the cell asks for, so something and sharp are the same moment at 24 MP. Larger cells first show the preview and then the photo. That case was not timed.

The next table is from the first of the two runs.

| A warm open of the 2 MP folder | Goal in CI | Linux | Windows | macOS |
| --- | --- | --- | --- | --- |
| Files of the store opened | at most 4 | 3 | 3 | 3 |
| Media files opened | 0 | 2 | 0 | 2 |
| Work of the decode threads | | 14 ms | 14 ms | 13 ms |
| Copy to the GPU in one frame, 95th percentile | | 0.9 ms | 0.5 ms | 2.5 ms |
| Passes of egui until all is sharp | at most 4 | 2 | 2 | 3 |
| Frames | | 2 | 2 | 3 |
| Wakes of the interface | at most 1 for each frame | 3 | 5 | 6 |

The media files were opened for their previews before the index of the store had answered (bug 332). After these runs the first jobs were made to wait for the index, so the two runs do not show that. Wakes are still above their goal: the command itself, the timers and the events of the window count too.

What was built:

- The open command brings the first screen with it, and the engine reads the index of the store beside the listing. The folder appears when the index has answered, or after 15 ms. The true shapes and the tiny pictures are in its first frame. When the sharp pictures of that screen come from the store within 10 ms, the first frame has them too.
- Stored thumbnails are read up to 16 at a time and go to the GPU in one copy. 150 ms after the screen is complete, the rows around it follow, up to 32 MB.
- Photos that were never seen show the preview from their first 128 KB before any of them is decoded.
- A scroll tells its speed and direction. Above 4 screens a second no file is opened, and above 2 only those near the place where the scroll is about to end. A test flings over 5,000 items and opens none on the way.
- Copies happen before the layout, so a frame draws what it has copied. They stop after about 1 ms, except in the first 200 ms of a folder. The first copy fills its whole layer, so wgpu has less to clear.
- The interface takes in the events of the engine once for each frame, and thumbnails outside of the screen start no pass.

Not measured: an opened picture while thumbnails are made (at most 5 ms slower), the first open after a restart, 10,000 and 100,000 items, a scale of 200%, and all of it on a computer with a GPU. Thumbnail threads run at normal priority.

### Before

First numbers from four runs of `bench.yml` on 28 December 2026, with the packs of T1 in place: [52200590677](https://github.com/udaysinh-git/FastMedia/actions/runs/52200590677), [52202126593](https://github.com/udaysinh-git/FastMedia/actions/runs/52202126593), [52206644725](https://github.com/udaysinh-git/FastMedia/actions/runs/52206644725) and [52211628227](https://github.com/udaysinh-git/FastMedia/actions/runs/52211628227). Each run gives the median of three passes, and the table has the lowest and the highest of these medians. 2 thumbnails are made at a time. Times run from the command to the end of the frame that shows it, before the screen does. The window has 20 visible cells on Linux and 12 on the other two, not the 54 of section 1, so an open here has less to do. Linux and Windows draw with a software adapter, macOS with the virtual GPU of the runner.

| Case | Target | Linux | Windows | macOS |
| --- | --- | --- | --- | --- |
| Warm, every cell shows something, 1,000 JPEGs of 2 MP | 33 ms | 182 to 273 ms | 106 to 309 ms | 52 to 62 ms |
| Warm, every cell sharp, same folder | 50 ms | 182 to 273 ms | 106 to 309 ms | 52 to 62 ms |
| Warm, every cell sharp, 60 JPEGs of 24 MP | 50 ms | 185 to 315 ms | 300 ms | 53 to 81 ms |
| Back to the folder before, 2 MP | 17 ms | 143 to 226 ms | 55 to 118 ms | 31 to 38 ms |
| Never seen, plates, 2 MP | 17 to 33 ms | 20 to 24 ms | 41 to 61 ms | 19 to 31 ms |
| Never seen, first picture, 24 MP | | 202 to 311 ms | 310 ms | 227 to 246 ms |
| Never seen, every cell shows something, 24 MP | 150 ms, embedded pictures | 2.2 to 3.4 s | 1.7 s | 1.1 to 1.3 s |
| Never seen, every cell sharp, 24 MP | 600 ms | 2.2 to 3.4 s | 1.7 s | 1.1 to 1.3 s |
| Never seen, every cell sharp, 2 MP | | 1.0 to 1.5 s | 0.6 to 0.9 s | 0.4 to 0.5 s |

"Something" and "sharp" are the same moment in every row, because the tiny pictures are stored but not shown yet (bug 320). The generated files have no embedded picture either, so the target of 150 ms had no chance here.

Windows has numbers for 24 MP from the last run only. In the three runs before it the program did not end after the 24 MP folder, and its results were lost (bug 331). The bench now writes them before it closes the window.

What a warm open of the 2 MP folder costs:

| | Goal in CI | Linux | Windows | macOS |
| --- | --- | --- | --- | --- |
| Files of the store opened | at most 4 | 2 | 2 | 2 |
| Bytes read from the store | | 1.1 MB | 1.1 MB | 1.2 MB |
| Media files opened or decoded | 0 | 0 | 0 | 0 |
| Work of the decode threads, all cells | | 4 to 6 ms | 15 to 18 ms | 9 to 16 ms |
| Copy to the GPU in one frame, 95th percentile | | 1.7 to 2.1 ms | 0.6 to 1.0 ms | 2.5 to 3.4 ms |
| Passes of egui until all is sharp | at most 4 | 4 | 4 | 4 |
| Frames | | 4 | 4 | 4 |
| Wakes of the interface | at most 1 for each frame | 4 | 9 to 11 | 8 |

These are medians. In one of 36 warm passes on macOS 2 media files were opened although their thumbnails were in the store (bug 332).

The store is no longer what a warm open waits for: 4 to 18 ms of work on two threads, from two files. What is left are the four frames. On Linux they add up to more than 140 ms even when the folder is opened again and nothing is read. Its scrolls have single frames of 130 to 180 ms, which the other two systems do not have, so the software adapter is the likely reason. On macOS a warm open of 12 cells took 52 to 81 ms, close to the target for sharp and well above the one for something. Fewer frames until the pictures are drawn is the next thing to gain.

A cold open is bound by the decoders. In the first run two threads spent 4.2 s on the 27 files of 24 MP that Linux opened before its 20 cells were full, so up to 7 files outside the screen were made before it was full.

Scrolling through 60 files with a full store on Linux, 5 of 320 frames came later than 1.5 refreshes, and 2 had a cell with a plate. In the folder of 1,000 files the scroll passes files that have never been seen, and 62 of 216 frames were late. On Windows and macOS most frames came late although the work of the interface took less than 5 ms at the 95th percentile, so the runners cannot show frames at their refresh rate and these counts say nothing about the app. At most 1 frame in 100 may be late by the target, which needs a machine with a GPU to check.

`storage.thumbnails_mb` had no effect when section 7 was written. Since the packs it has one on Linux and macOS: after the same work the store has 21 to 24 MB and 70 MB with a limit of 1024 MB, and 1 MB or less with a limit of 1 MB. On Windows it has 25 MB with both (bug 334).

Not measured: the first open after a restart, 10,000 and 100,000 items, a scale of 200%, and an opened picture while thumbnails are made.
