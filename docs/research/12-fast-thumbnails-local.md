# Fast thumbnails from local files

Research date: 28 December 2026. Scope: how fast one thumbnail can be made from a local file, and how many per second the machine can make. Remote places, the cache format, scheduling and the GPU side are covered by separate reports.

No build or benchmark was run for this report. Every number has one of these marks:

- (S) published by a source linked in the text or at the end of section 12
- (E) estimate, with the reasoning given
- (C) read directly from the code or from a file

## 1. Where the time goes today

### 1.1 Shared path

A visible row goes through `Core::schedule_thumbs`, then a slot thread, then `ThumbJob::picture` (store lookup, open, embedded preview, scaled decode, resize, sRGB, rotation, QOI packing, store write), then `shrink_thumb` to the bucket, then upload. Buckets are 128, 256, 512 and 640 px. The store keeps 320 and 640 px.

Avoidable cost that every still format pays:

| Cost | Where | Detail |
|---|---|---|
| Whole file read | `fm-vfs/src/open.rs` | (C) Files up to 64 MB are read whole before any header is looked at. `Parts` in `fm-decode/src/input.rs` can read ranges, but uses the whole buffer once it exists. RAW and PSD lose their ranged path this way. Bug 183. |
| Path queried twice | `open.rs` | (C) `fs::metadata`, then open, then `file.metadata()`. |
| Store write before display | `thumbs/job.rs` | (C) QOI packing, temp file, write and rename all finish before the texture is uploaded. Closing a freshly written file on Windows often takes 1 to 10 ms or more with Defender active (S, [Szorc](https://gregoryszorc.com/blog/2021/04/06/surprisingly-slow/)). The user waits for that. |
| Four or five pixel passes | `thumb.rs`, `resize.rs`, `linear.rs` | (C) u8 to f32 linear, box filter, Lanczos in f32 RGBA, back to u8, then a second full f32 pass for sRGB even when the source is sRGB, a per pixel rotation, and a second Lanczos from tier to bucket. |
| Decode at twice the size | `thumb.rs` | (C) `decode_thumb` asks for `2 * edge`. |
| Few threads | `engine.rs` line 308 | (C) `(logical / 2 - 1).clamp(2, 6)`: 6 on an 8 core, 16 thread laptop, 3 on a CPU with 8 logical cores. |
| Two slots for films, songs, models and folders | `thumbs/mod.rs`, `SLOW_JOBS` | (C) One slow film blocks half of them for up to 10 s (`MOST`). |
| No thread priority | whole workspace | (C) The architecture document asks for below normal priority. No code sets it. |
| Slot waits for IO and for the scheduler | `runtime.rs` | (C) Each finished job makes a round trip to the scheduler thread before the slot gets new work. |

The size of the pixel path problem can be read from the benchmarks of the resize crate we already use. Shrinking 4928x3279 to 852x567 on one AVX2 thread takes 2.65 ms for RGB8 with a box filter, 13.5 ms for RGB8 with Lanczos3, 43 ms for RGBA f32 with a box filter and 66 ms for RGBA f32 with Lanczos3 (S, `benchmarks-x86_64.md` of fast_image_resize, Ryzen 9 5950X). Our box prefilter and table conversions are scalar, so they come on top.

### 1.2 Large files that get no thumbnail

`Limits::for_thumbnail` in `fm-core/src/decode.rs` allows 64 MB of output and working memory. Several decoders need more than that before they can shrink, and then fail. All of these are computed from the code (C); none was tried on a real file.

| Format | Fails above about |
|---|---|
| Progressive JPEG 4:2:0 | 21 MP |
| Progressive JPEG 4:4:4 | 11 MP |
| 10 bit HEIC or AVIF without a usable embedded thumbnail | 4 MP |
| JPEG XL, 8 bit | 8 MP |
| TIFF, 8 bit / 16 bit | 8 MP / 4 MP |
| WebP lossy / lossless | 11 MP / 8 MP |
| PSD without preview, 8 bit / 16 bit | 16.7 MP / 8 MP |
| Interlaced PNG | 16 to 22 MP |
| Any still above 200 MB on disk | `PREFETCH_INPUT` |

### 1.3 Per media type

Costs are estimates for one thread of a mid range laptop with the file in the page cache, unless marked.

| Type | Path today (C) | Cost today |
|---|---|---|
| JPEG 24 MP | Whole read, previews checked, zune-jpeg scaled decode at 1/8 (tier 320) or 2/8 (tier 640), pixel passes | 60 to 110 ms (E). The repo's own budget is 90 ms at 2/8. Another viewer measured 126 ms with jpeg-decoder on a 24 MP file (S, [vislo](https://github.com/juninmd/vislo/pull/37)). |
| JPEG with EXIF 160x120 | Serves bucket 128 only, whole file still read | 3 to 15 ms (E) |
| JPEG with large MPF preview | The preview is decoded at full size, then shrunk | 15 to 40 ms (E) |
| PNG 12 MP | Full RGBA frame, then resize, checksums verified | 150 to 300 ms (E). Full decode of 6 MP took 129 ms on a 2019 laptop CPU (S, [Google](https://github.com/google/decoder-benchmarks-for-rust)); older crate version. |
| WebP 12 MP | Full decode, expanded to RGBA | 100 to 200 ms (E) |
| HEIC 12 MP, bucket 128 or 256 | Smallest embedded `thmb` | 5 to 15 ms (E) |
| HEIC 12 MP, bucket 512 or 640 | All tiles decoded at full size, 4 threads per picture | 85 ms on 4 threads, 211 ms on 1 thread on Windows CI machines (S, [heifer](https://github.com/HarpeLm/Heifer)) |
| AVIF 12 MP | Same shape as HEIC | 150 to 300 ms (E) |
| JPEG XL 12 MP | Full decode, session started twice | 150 to 400 ms (E) |
| TIFF | Full decode, pyramids and embedded previews ignored | 50 to 300 ms (E) |
| RAW 40 MB | Whole read, every candidate JPEG loaded, CR3 searched byte by byte, largest JPEG decoded scaled | 60 to 200 ms cached, more from a cold disk (E) |
| PSD | Whole read under 64 MB. The 160 px resource serves bucket 128 only | 5 ms or 100 to 400 ms (E) |
| EXR | Whole read, `preview` attribute and mip levels ignored | 50 to 500 ms (E) |
| SVG | Rendered at twice the tier | 2 to 30 ms (E) |
| PDF first page | Whole read, two 16 MB threads per page | 30 to 200 ms (E) |
| Film | Own libmpv instance, load, probe, seek, polled frame, draw, sometimes a second seek or load | 100 to 350 ms warm, plus a few hundred ms for the first instance (E) |
| Song cover | Also through libmpv | 50 to 150 ms (E) |
| 3D model | Global lock, full model and textures, GPU readback | 100 ms to several s (E) |

### 1.4 Film path in detail

`fm-video/src/extract.rs` starts libmpv (a 159.6 MB DLL) and keeps an instance for 10 s after its last job. For each file (C):

1. `loadfile` with a 10 percent start opens the demuxer, probes, sets up decoder, video output and audio chain.
2. Up to 100 property calls look for cover art. If mpv did not select the cover, the file is closed and loaded again.
3. The frame is found by polling every 4 ms. The render callback does nothing, so wakeups are missed.
4. A 16x16 dummy frame is drawn before the real one.
5. If 95 percent of the picture is dark, it seeks again to 25 percent.
6. `stop` plus another polling loop ends the job.

The decoder runs with 2 threads and `skiploopfilter=nonkey`, so the keyframe itself still gets the loop filter. H.264 in FFmpeg uses frame threads, which cannot speed up a single frame and add a frame of delay.

## 2. JPEG

### Embedded thumbnails

EXIF gives about 160x120. That is enough for bucket 128 and as a first picture for the larger ones. MPF previews are often 1920 px or more and should be decoded with the scaled path.

Rules for trusting one:

- Take the orientation from the main image, as `jpeg.rs` does.
- Compare the aspect ratio after trimming black bars, as `trim_bars` does.
- An editor may leave the old thumbnail in place. A wrong aspect ratio catches crops. A colour edit is only caught by replacing the preview with a real decode, so an undersized preview must always be followed by one.

APP1 is at most 64 KB and normally comes first. A 128 KB head read covers it. One comparable viewer reads 64 KB and reports a median of 0.9 ms per JPEG thumbnail on a folder where previews exist (S, [PNGCrushCS](https://github.com/Hawkynt/PNGCrushCS/pull/1730), on a loaded machine). MPF previews sit after the main image, so they need one more ranged read at the offset given by the MPF index.

### Reduced decode

A 1/8 decode still has to walk every Huffman symbol, because baseline JPEG has no index of blocks. A partial read therefore cannot give a full 1/8 picture. What can be skipped is the work after parsing:

- libjpeg-turbo sets `ac_needed` to false at 1/8 and steps over the AC values without storing them (S, [jdhuff.c](https://raw.githubusercontent.com/libjpeg-turbo/libjpeg-turbo/main/src/jdhuff.c)).
- zune-jpeg 0.5.19 has a fast scaled path, but it still dequantises and stores all AC coefficients, then clears up to 64 values per block and uses only DC (C, `src/mcu.rs`, `src/scaled.rs`). A DC only variant of `decode_mcu_block_fast` is a small patch. Expected gain on the entropy stage: 1.2 to 1.5 times (E).
- The fast path is skipped for files with restart intervals (C). Some cameras write them (which ones was not checked), so this is worth fixing in the same patch.
- Progressive files put DC in the first scan. Stopping there gives the 1/8 picture after a small part of the file, commonly 10 to 20 percent (E). zune-jpeg buffers all scans today. This also removes the memory failure in 1.2.

Asking for 1x the tier in place of 2x lets a 24 MP file use 1/8 (750 px) for tier 640, where it uses 2/8 today, and lets a 12 MP file use 1/8 (500 px) for tier 320.

### Which library

| Library | Evidence |
|---|---|
| libjpeg-turbo | 84 ms for 6 MP full decode on a 2019 laptop, jpeg-decoder 126 ms (S, Google, archived) |
| zune-jpeg | Its README claims full decode within 10 ms of libjpeg-turbo (S). |
| jpeg-decoder | 215 ms at half scale against 228 ms for a full zune-jpeg decode of 24 MP (S, vislo) |
| mozjpeg | An encoder project. Its decoder is libjpeg-turbo. |

No published benchmark of zune-jpeg against libjpeg-turbo at 1/8 was found. The planned experiment E1 (turbojpeg at 2/8, add it if it is over 1.3 times faster) should be repeated at 1/8, where the DC shortcut favours libjpeg-turbo.

Reference points for a full thumbnail: about 43 ms for 24 MP to 320x240 with Pillow `draft` and 44 ms with pyvips ([one author's test](https://python.plainenglish.io/pillow-vs-opencv-vs-pyvips-on-a-24-megapixel-jpeg-one-line-made-pillow-2-9x-faster-f6fd964e73b7), seen as a search excerpt only).

## 3. Other stills

| Format | Fastest route | Notes |
|---|---|---|
| PNG | Feed rows straight into the existing `BoxFilter`, skip the RGBA frame, call `ignore_checksums(true)` | `png` 0.18.1 already uses fdeflate and is close to spng: 129 ms against 102 ms at 6 MP (S, Google, older version). The gain is in memory traffic and the resize, 1.3 to 2 times (E). `rows.rs` only reduces above 8192 px today. |
| WebP | libwebp with `use_scaling`, `no_fancy_upsampling` and `bypass_filtering` | Scaling happens after reconstruction, so it saves memory and colour work and little entropy time. Google's docs only say "some CPU can be saved too" (S). No timing found. Use an EXIF thumbnail when the file has one. |
| HEIC | Smallest `thmb` that is at least the bucket, JPEG `thmb` items (bug 268), tile preview with 1 thread per picture when the queue is full | `decode_thumbnail_with_options` picks the smallest. `decode_reader_preview_rgba8` avoids the whole read. One thread per picture costs 211 thread ms for 12 MP; four threads cost 340 (S, heifer). Throughput is 1.6 times higher with one thread each. |
| AVIF | Same as HEIC, plus dav1d with one thread | Few AVIF files carry thumbnails. |
| Grids | Decode every tile | A single tile is a crop of the scene, so it cannot stand for the picture. |
| JPEG XL | Stop after the LF groups and call `flush_pixels`, which renders the 1/8 image | Works for VarDCT files. The LF part is a small share of the file, so 3 to 8 times faster is plausible (E). Lossless modular files need a full decode. The output is still full size, so memory needs a budget. |
| TIFF | Use a reduced page or SubIFD (`NewSubfileType` 1) that covers the bucket | Otherwise box filter strip by strip. |
| RAW | Read the IFDs with ranged reads, load one JPEG: the smallest that covers the tier | Sony A7C II files hold 160x120 (8 KB), 1616x1080 (300 KB) and 7008x4672 (2 to 6 MB) (S, [RawThumbProvider](https://github.com/Bristopher/RawThumbProvider)). That tool reads the preview at a median of 14.7 ms, 2.1 s for 121 files. |
| CR3 | Parse the boxes: `THMB`, `PRVW`, and the full JPEG in the first track | Replaces the byte search. |
| PSD | Resource 1036 for bucket 128 and as a first picture | Composite by rows for the rest. |
| EXR | `preview` attribute first, then a mip level | |
| SVG | Render at 1x the tier with the usual antialiasing | |

RAW previews at other makers: Canon CR3, Nikon NEF and Fujifilm RAF are generally known to carry a large JPEG, and older Sony bodies stop at 1616x1080. Only the Sony A7C II sizes above were verified. The files in `corpus/` should be read with a small test to fill in the rest.

## 4. Resize and colour

The two crate numbers in 1.1 set the direction: 8 bit RGB with SIMD is 5 to 16 times faster than f32 RGBA.

Proposed single pass for 8 bit sRGB input without alpha:

1. Decode to RGB8 at the smallest scale that covers the target.
2. If the ratio is above 3, box filter to about 2x. Otherwise skip this.
3. One `fast_image_resize` pass in U8x3 with Lanczos3, straight to the bucket size.
4. Rotate as whole rows and blocks, and add alpha during the copy into the upload buffer.

Make the store tier from the same decode after the upload. Files with a wide profile get a 3D or matrix step on the small output only.

Linear light matters for fine bright detail at large ratios. JPEG scaled decoding already averages in gamma space, so a linear pass over its result gives little back. Keep linear for PNG and other full decodes at ratios above 3, done as an 8 to 16 bit table plus integer sums. `Linear::new` for 16 bit rebuilds a 65,536 entry `powf` table per call; that should be a static.

GPU resize is a poor fit here. The scaled source is under 1 MB and a SIMD resize takes under 2 ms (E), which is about what an extra upload and render pass would cost.

## 5. Films

### 5.1 Can we reach FFmpeg through the libmpv we ship?

No. The export table of the pinned `libmpv-v0.42.0-x86_64-w64-mingw32-gpl.zip` was parsed. `libmpv-2.dll` has 130 exports. Those seen are `mpv_*` functions and Java hooks of libbluray, and no `av_*`, `avcodec_*`, `avformat_*` or `sws_*` names were found. FFmpeg is linked inside and hidden (C).

So FFmpeg's libraries have to be shipped next to it. The general shared builds published by [FFmpeg-Builds](https://github.com/BtbN/FFmpeg-Builds/releases) are around 85 to 95 MB zipped (S), most of it encoders and filters we do not need. A trimmed build with demuxers, parsers, decoders, swscale and dav1d should be 10 to 15 MB (E). On Linux and macOS the package manager's mpv normally depends on shared FFmpeg libraries, which could be loaded at run time. Version handling there was not checked.

### 5.2 The direct route

1. `avformat_open_input` with our own `AVIOContext`. Set `probesize` to about 1 MB and `fpsprobesize` to 0. Skip `avformat_find_stream_info` when the container already gave codec, size and extradata (MP4 and MKV usually do). mpv has a similar automatic rule and notes that the call "can also make startup slower" (S, mpv manual).
2. Look for a stream with `AV_DISPOSITION_ATTACHED_PIC`. FFmpeg exposes MP4 `covr`, MP4 timed thumbnails and Matroska attachments this way (S, `mov.c`, `matroskadec.c`). If present, decode that packet and stop.
3. Set `discard = AVDISCARD_ALL` on every stream except the video.
4. `av_seek_frame` to 10 percent with `AVSEEK_FLAG_BACKWARD`. The MP4 sample table and MKV cues give the byte offset, so only the index and one keyframe are read.
5. Open the decoder with `thread_count = 1`, `skip_frame = AVDISCARD_NONKEY`, `skip_loop_filter = AVDISCARD_ALL`.
6. Send one keyframe packet, then a null packet to drain. Without the drain, a decoder with B frames holds the picture back until several more packets arrive.
7. If the picture is dark, try 25 percent with the same open file, after `avcodec_flush_buffers`.
8. `sws_scale` with an area filter from YUV directly to the bucket size. HDR needs a tone mapping step on the small picture.

`lowres` does not help modern films. FFmpeg offers it for MPEG-1, MPEG-2, MPEG-4 part 2 and MJPEG, and the H.264, HEVC, VP9 and dav1d wrappers do not declare it (S, FFmpeg source).

### 5.3 What others do

| Tool | Method |
|---|---|
| ffmpegthumbnailer | Links FFmpeg. Always calls `avformat_find_stream_info`, seeks, decodes until a key frame comes out, prefers streams named `cover.*` when asked (S, `moviedecoder.cpp`) |
| thumbfast | Keeps a second mpv process: `hr-seek=no`, `skiploopfilter=all`, `vd-lavc-threads=2`, `sws-scaler=fast-bilinear`, `hwdec=no` by default (S, `thumbfast.lua`) |
| Totem | GStreamer playbin, key unit seeks, several positions between 10 and 90 percent until the picture is varied enough (S, `totem-video-thumbnailer.c`) |
| Windows Explorer | Shell thumbnail handlers. Icaros replaces them with FFmpeg; one user reports a folder of about 100 films as almost instant, against a couple of seconds for Media Preview (forum report, no measurement) |
| VLC, macOS Quick Look | Method not verified. |

### 5.4 Hardware decode

Not worth it for one frame. The session has to be created per file and codec, the surface copied back, and the number of sessions is limited. FFmpeg has an open report of keyframes that fail in D3D11VA and decode in software (S, [ticket 10374](https://lists.ffmpeg.org/archives/list/ffmpeg-trac@ffmpeg.org/thread/VIFOX3Z6HGONGC72YOQZ7QWPIEZVWWAK/)). Mozilla found a Windows hardware decoder that buffered 1 s of frames before the first output (S, [bug 1141139](https://bugzilla.mozilla.org/show_bug.cgi?id=1141139)). No timing of a single frame, hardware against software, was found. The one case to test later is 8K and 4K 10 bit HEVC, with one long lived device and one session at a time.

### 5.5 Time per film

No source gives milliseconds per thumbnail by codec. The HEVC figure can be derived. heifer decodes a 12 MP iPhone photo in 211 ms on one thread of a Windows CI machine and takes 1.17 to 1.38 times as long as FFmpeg on the same streams (S). That puts FFmpeg at about 13 ms per megapixel for photo quality, so 110 ms for a 4K keyframe and 28 ms for 1080p as an upper figure. Film keyframes have fewer bits per pixel, and the loop filter is skipped.

Estimates (E) for one thread, file on SSD, with 3 to 8 ms for open, seek and scaling included:

| Keyframe | libmpv today | FFmpeg direct | Direct, hardware |
|---|---|---|---|
| H.264 1080p | 100 to 200 ms | 15 to 25 ms | 40 to 120 ms |
| H.264 4K | 150 to 300 ms | 50 to 90 ms | 50 to 130 ms |
| HEVC 1080p | 100 to 200 ms | 15 to 30 ms | 40 to 120 ms |
| HEVC 4K | 150 to 350 ms | 50 to 110 ms | 50 to 130 ms |
| AV1 1080p | 100 to 200 ms | 15 to 30 ms | 40 to 120 ms |
| AV1 4K | 150 to 350 ms | 50 to 100 ms | 50 to 130 ms |

Linking FFmpeg directly beats libmpv for this job by about 3 to 7 times per 1080p film and 2 to 4 times per 4K film. Throughput gains more, because each film needs one thread and little state: 6 films at once where there are 2 today, for 10 to 20 times more 1080p films per second (E).

### 5.6 Recommendation

Ship a small `fm-ffmpeg` crate, written by us, that loads a trimmed FFmpeg build and implements the existing `MediaThumbs` trait. Pin the FFmpeg major version, since its structs change between majors.

Order of sources for a film: attached picture, our keyframe extractor, then the current libmpv extractor if FFmpeg is missing, fails, or passes 1 s. Until that ships, change the mpv extractor in place: wake on the render callback, `skiploopfilter=all`, one thread, no dummy draw. That should save 10 to 40 ms per film (E).

FFmpeg parses untrusted files in our process. mpv already does the same today. A helper process that stays alive would contain a crash, at the price of 10 to 30 ms once for the start on Windows (S, Szorc).

Song covers should use `lofty`, which is already in the workspace: 1 to 5 ms including the JPEG decode (E).

## 6. System thumbnail caches

| System | Call | Limits |
|---|---|---|
| Windows | `IThumbnailCache::GetThumbnail` with `WTS_INCACHEONLY` | Up to 1024 px. `WTS_LOWQUALITY` is set when the result is smaller than asked. Returns only what is already cached (S, [Microsoft](https://learn.microsoft.com/en-us/windows/win32/api/thumbcache/nf-thumbcache-ithumbnailcache-getthumbnail)). |
| Windows | `IShellItemImageFactory::GetImage` with `SIIGBF_THUMBNAILONLY` and `SIIGBF_INCACHEONLY` | Simpler. Without the first flag it returns icons. Still touches the disk. |
| Linux | `~/.cache/thumbnails/{normal,large,x-large,xx-large}` at 128, 256, 512, 1024 px | PNG named by the MD5 of the file URI (S, [freedesktop](https://specifications.freedesktop.org/thumbnail/latest-single/)). Check `Thumb::MTime` against the file. |
| macOS | `QLThumbnailGenerator` with a low quality and a final representation | No cache only mode is known to me. Apple's page could not be read, so this row is unverified. |

Use them as a first picture only, then replace it with ours. Coverage is whatever folders the user has browsed in the file manager. Pitfalls are crops, film strip borders, old pictures after an edit, and unknown colour handling. No published time per call was found; 1 to 5 ms is a guess to be tested by batch 8, which should be dropped if the median is above 5 ms.

Never ask Windows to extract. Microsoft's RAW extension took a median of 20.7 s per Sony file in one test (S, RawThumbProvider).

Films gain most, since they are the slowest type. For JPEG the EXIF preview is as fast and always covers the current file.

## 7. File reading and threads

### Reading

- Read a 128 KB head first, and go on only when the decoder asks. This is the main IO change.
- Keep `read` in place of mmap. A mapped file that shrinks raises an exception, as the comment in `open.rs` says.
- `FILE_FLAG_SEQUENTIAL_SCAN` had little effect in Microsoft's own test of whole file reads (S, [Raymond Chen](https://devblogs.microsoft.com/oldnewthing/20221130-00/?p=107505)). Set it for whole reads of large files, and leave it off for head reads.
- Defender scans when a file is opened, unless the files are on a Dev Drive with performance mode (S, [Microsoft](https://learn.microsoft.com/en-us/defender-endpoint/microsoft-defender-endpoint-antivirus-performance-mode)). Open each file once.
- Overlapped IO and IOCP bring little here: cached reads complete synchronously anyway. A thread pool matched or beat io_uring in a test on 328,000 files (S, [Rust forum](https://users.rust-lang.org/t/help-understanding-why-io-uring-io-performs-worse-than-stdlib-in-a-thread-pool/97853)).
- SSD: let 2 to 4 threads read ahead of the decoders. HDD: one reader, in listing order, with a queue of head reads. A hard disk gives roughly 80 to 120 random reads per second (E), so the number of reads per file sets the limit there.

### Threads

- Use physical cores plus half of the extra logical ones: 12 on an 8 core, 16 thread laptop. Leave one core free while a picture is open, and drop to 2 while a film plays.
- Give every decoder one thread while more pictures are waiting than there are workers. HEIC, JXL and TIFF use 4 each today.
- Set `THREAD_PRIORITY_BELOW_NORMAL`, which Microsoft recommends for CPU heavy background threads (S, [scheduling](https://learn.microsoft.com/en-us/windows/win32/procthread/scheduling-priorities)). Leave out `THREAD_MODE_BACKGROUND_BEGIN` for visible rows, because it also lowers IO priority. Avoid efficiency QoS for visible rows, since it may keep the threads on little cores. On macOS use the `utility` class, on Linux a `nice` value of 5.
- Films get their own count: half of the workers, at least 2.
- Give each worker a queue of two jobs, so it never waits for the scheduler. Visible rows still go first.
- Keep the decode buffers and the `Resizer` per worker.

The effect of threads alone is visible in Geeqie: 200 JPEGs of 24 MP went from 5.33 s to 0.99 s on a 10 core Mac when it moved from one thread to up to 8 and took cache writes off the main thread (S, [pull request 2823](https://github.com/BestImageViewer/geeqie/pull/2823)).

## 8. Ranked changes

Size: S is about an hour for a developer agent, M a session, L several sessions. Gains are estimates unless a source is named above.

| # | Change | Where | Gain | Risk | Size |
|---|---|---|---|---|---|
| 1 | FFmpeg keyframe extractor behind `MediaThumbs`, libmpv as fallback | new `crates/fm-ffmpeg`, `fm-shell/src/media_thumbs.rs`, `native/` | 2 to 7 times per film | New native library to build for three systems | L |
| 2 | Films in their own, larger slot count | `fm-engine/src/thumbs/mod.rs` | 3 to 4 times more films per second with change 1 | Memory with 4K films, about 15 to 40 MB each | S |
| 3 | Show the undersized preview at once, replace later | `fm-engine/src/thumbs/job.rs` | First picture in 1 to 3 ms in place of 60 to 110 ms for camera JPEGs | A visible swap | M |
| 4 | More workers, below normal priority, two jobs per worker | `fm-engine/src/engine.rs`, `runtime.rs` | 1.5 to 2 times throughput, 3 times on 8 logical cores | Heat and battery | M |
| 5 | Upload first, write the store later | `thumbs/job.rs` | 2 to 12 ms per thumbnail on Windows | Lost work on a crash, harmless | S |
| 6 | Head reads and ranged reads | `fm-vfs/src/open.rs`, `fm-decode/src/input.rs` | RAW: 300 KB read in place of 40 MB. Up to 10 times on cold disks | Decoders that assume a whole buffer | M |
| 7 | One u8 SIMD pass, sRGB shortcut, 1x target | `thumb.rs`, `resize.rs`, `linear.rs` | 3 to 10 ms per JPEG, 2 to 3 times on PNG with change 9 | Slight change in look; compare against saved pictures | M |
| 8 | Raise the memory limits with a shared budget | `fm-core/src/decode.rs` | Large files get a thumbnail at all | Peak memory | S |
| 9 | Box filter by rows | `rows.rs` | 1.3 to 2 times on PNG, TIFF and BMP, and far less memory | Low | S |
| 10 | DC only entropy path, restart markers in the fast path, first scan stop | patch to zune-jpeg, `jpeg.rs` | 1.2 to 1.5 times baseline, 3 times or more progressive | Maintaining a patch | L |
| 11 | Scaled decode of MPF and RAW previews | `jpeg.rs` | 3 to 5 times on those files | Low | S |
| 12 | turbojpeg at 1/8 | `jpeg.rs` | Unknown, measure first | C library | S to test |
| 13 | CR3 parser, smallest covering RAW preview | `raw.rs` | 3 to 10 times on RAW | New parser on untrusted input | M |
| 14 | HEIC: best `thmb`, JPEG items, one thread | `heif.rs` | 1.6 times throughput, more when a larger thumbnail exists | Low | M |
| 15 | JXL LF stop, TIFF pages, EXR preview | `jxl.rs`, `tiff.rs`, `exr.rs` | 3 to 8 times on files that allow it | Low | M |
| 16 | Song covers through `lofty` | `fm-shell/src/media_thumbs.rs` | 20 times or more | Low | S |
| 17 | System cache as first picture | new module | Films appear in a few ms where Explorer has been | Old or cropped pictures | M |
| 18 | libwebp scaled decode | `webp.rs` | Unknown, likely 1.5 times | C library | M |

## 9. Targets

Machine: 8 cores, 16 threads, NVMe SSD, 256 px bucket, file cache warm, our own store empty.

| Type | ms per thumbnail, one thread (median) | Thumbnails per second, whole machine |
|---|---|---|
| Camera JPEG, first picture from EXIF | 2 | 1500 |
| JPEG 24 MP, final | 45 | 150 |
| JPEG 12 MP, final | 25 | 280 |
| JPEG 1 to 2 MP | 4 | 1200 |
| PNG 12 MP | 90 | 70 |
| WebP 12 MP | 90 | 70 |
| HEIC 12 MP with `thmb` | 8 | 700 |
| HEIC 12 MP, tiles | 160 | 45 |
| RAW with a medium preview | 12 | 500 |
| Film 1080p | 25 | 200 |
| Film 4K | 90 | 60 |
| Song cover | 4 | 1000 |

Checks against published results: MagicScaler makes a 150 px thumbnail from a 1 MP JPEG in 3.9 ms on one thread, and 12 files in 11.07 ms on 6 cores, which is about 1080 per second (S, [PhotoSauce](https://github.com/saucecontrol/PhotoSauce)). Geeqie reaches about 200 per second at 24 MP on a 10 core Mac. No independent thumbnail comparison of XnView, FastStone, FastRawViewer or Photo Mechanic was found. The only published one comes from a vendor, measures paging through pictures, and contradicts itself between two pages.

For the owner this means a screen of 40 camera JPEGs shows its first pictures within 50 ms and final ones within 300 ms, and a screen of 40 films at 1080p is done within 250 ms.

## 10. Benchmark

`crates/fm-bench/src/main.rs` is empty today. Give it one command:

```
fm-bench thumbs <folder> [--edge 256] [--threads N] [--cold] [--type jpeg] [--video ffmpeg|mpv] [--json out.json]
```

- It uses the same `ThumbJob` and `MediaThumbs` code as the app, with the store in a temporary folder and a null upload.
- Stages per file: open, read (with bytes), preview, decode, resize, colour and rotation, pack, store write. For films: open, seek, decode, scale.
- Output per type: count, failures, p50, p95 and max per stage, thumbnails per second, CPU use, peak memory, and time to the first and the 40th thumbnail.
- `--cold` drops cached data by opening with `FILE_FLAG_NO_BUFFERING` once on Windows. That trick has to be tested; a reboot is the fallback.
- Failures are listed by name, since a missing thumbnail is worse than a slow one.

CI generates its corpus: 100 JPEGs at 24 MP, 50 at 12 MP progressive, 50 PNG, and 20 films each of H.264, HEVC and AV1 at 1080p and 4K, 10 s long. Shared runners are noisy, so CI fails only when a median is more than 1.5 times the stored one, or on any failed file. It compares two builds in the same run where possible. On the owner's machine the command is run on real folders and the JSON kept outside the repo.

## 11. Build batches

Each batch owns its files. Batch 1 comes first because the others are checked with it. The rest are in order of gain and can run side by side.

### Batch 1: benchmark command

Files: `crates/fm-bench/`.
Accept: prints p50 and p95 per stage for a folder of 200 mixed files.
Two runs in a row differ by less than 10 percent in thumbnails per second.

### Batch 2: films through FFmpeg

Files: new `crates/fm-ffmpeg/`, `crates/fm-shell/src/media_thumbs.rs`, `native/`. Includes song covers through `lofty`. Two or three sessions.
Accept: p50 at most 25 ms for 1080p and 90 ms for 4K on one thread, at least 3 times faster than `--video mpv`.
Of 60 test films, 60 give a picture, counting the fallback; song covers p50 at most 5 ms.

### Batch 3: engine slots and order of work

Files: `crates/fm-engine/src/engine.rs`, `runtime.rs`, `thumbs/mod.rs`, `thumbs/job.rs`. Changes 2, 3, 4 and 5.
Accept: 24 MP JPEG throughput at least 1.6 times the old build, and first picture p50 at most 5 ms for JPEGs with EXIF.
Opening a 24 MP picture while 500 thumbnails run takes at most 10 percent longer than when idle.

### Batch 4: pixel path and limits

Files: `crates/fm-decode/src/thumb.rs`, `resize.rs`, `linear.rs`, `rows.rs`, `crates/fm-core/src/decode.rs`. Changes 7, 8 and 9.
Accept: resize, colour and rotation together at most 3 ms p50 for a 24 MP JPEG at 256 px, and PNG 12 MP at most 90 ms.
A 48 MP progressive JPEG, a 24 MP TIFF and a 24 MP JXL each give a thumbnail, with peak memory under 1 GB.

### Batch 5: reading less, and RAW

Files: `crates/fm-vfs/src/open.rs`, `crates/fm-decode/src/input.rs`, `raw.rs`, `psd.rs`. Changes 6 and 13.
Accept: at most 1 MB read for a 40 MB ARW, NEF, CR3 or RAF with a medium preview, and p50 at most 12 ms.
At most 256 KB read to serve bucket 128 from a JPEG with an EXIF thumbnail.

### Batch 6: JPEG

Files: `crates/fm-decode/src/jpeg.rs`, a vendored zune-jpeg patch. Changes 10, 11 and 12.
Accept: 24 MP baseline p50 at most 45 ms, and at most 1.3 times turbojpeg at 1/8 on the same file.
24 MP progressive p50 at most 40 ms.

### Batch 7: HEIC, JXL, TIFF, EXR, WebP

Files: `heif.rs`, `jxl.rs`, `tiff.rs`, `exr.rs`, `webp.rs` in `crates/fm-decode/src/`. Changes 14, 15 and 18.
Accept: 100 HEIC files of 12 MP at 512 px run at least 1.5 times faster than the old build.
12 MP lossy JXL p50 at most 60 ms.

### Batch 8: system caches

Files: new module `crates/fm-shell/src/system_thumbs.rs`, wired in after batch 3 is merged. Change 17.
Accept: a cached Windows thumbnail arrives in at most 5 ms p50, a miss costs at most 1 ms.
Our own picture replaces it in 100 percent of cases, and no extraction by Windows is ever started.

## 12. Not verified

- Every (E) figure, above all the cost of the current code. Batch 1 settles these.
- libmpv time per film on a release build. Bug 206 records only a debug build.
- Time per call for the Windows and macOS caches.
- Single frame hardware decode time.
- zune-jpeg against libjpeg-turbo at 1/8.
- Preview sizes of Canon, Nikon, Fujifilm, Olympus and Panasonic files.
- The size of a trimmed FFmpeg build, and FFmpeg library versions on Linux and macOS.

Further source files read: [ffmpegthumbnailer](https://raw.githubusercontent.com/dirkvdb/ffmpegthumbnailer/master/libffmpegthumbnailer/moviedecoder.cpp), [thumbfast](https://raw.githubusercontent.com/po5/thumbfast/master/thumbfast.lua), [Totem](https://gitlab.gnome.org/GNOME/totem/-/raw/master/src/totem-video-thumbnailer.c), [mpv options](https://raw.githubusercontent.com/mpv-player/mpv/master/DOCS/man/options.rst), [FFmpeg libavcodec](https://github.com/FFmpeg/FFmpeg/tree/master/libavcodec), [fast_image_resize benchmarks](https://github.com/Cykooz/fast_image_resize/blob/main/benchmarks-x86_64.md), [heifer benchmarks](https://github.com/HarpeLm/Heifer/blob/HEAD/docs/BENCHMARKS.md), [WebP API](https://developers.google.com/speed/webp/docs/api).

## Measured

The command `fastmedia --bench-thumbs <folder>` runs the engine of the app without a window. These are its first numbers, from release builds in four runs of `bench.yml` on 28 December 2026: [52200590677](https://github.com/udaysinh-git/FastMedia/actions/runs/52200590677), [52202126593](https://github.com/udaysinh-git/FastMedia/actions/runs/52202126593), [52206644725](https://github.com/udaysinh-git/FastMedia/actions/runs/52206644725) and [52211628227](https://github.com/udaysinh-git/FastMedia/actions/runs/52211628227). The first two were stopped on Windows after this part was done. They were taken after films went to FFmpeg and thumbnails were stored as BC7 in packs, so they describe that state and not the one in section 1.

Conditions: hosted runners with 4 logical cores (macOS: 3), 2 thumbnails at a time, long edge 320, empty store. The pictures are generated noise with the grain of a camera, 0.4 bytes for each pixel as JPEG and without previews. Each file is copied many times, so the files were probably in the cache of the system. The runners are not equal: most medians differ by up to 1.8 times between two runs, and those of short work on macOS by more. The machine of the estimates is faster than these, so an estimate that is missed by a third says little.

Each cell has the median in ms and the thumbnails per second, both as the middle of the four runs.

| Files | Estimate, ms | Linux | Windows | macOS | Most of the time on Linux, ms |
|---|---|---|---|---|---|
| JPEG 24 MP | 60 to 110 | 140, 14.2/s | 162, 12.2/s | 171, 11.5/s | decode 104, blocks 16, resize 15 |
| JPEG 12 MP |  | 105, 18.8/s | 120, 16.4/s | 125, 15.3/s | decode 59, resize 26, blocks 13 |
| JPEG 12 MP, progressive |  | 217, 9.1/s | 257, 7.7/s | 242, 8.2/s | decode 168, resize 27, blocks 13 |
| JPEG 2 MP |  | 43, 47/s | 50, 39/s | 49, 40/s | resize 18, decode 11, blocks 9 |
| PNG 12 MP | 150 to 300 | 372, 5.3/s | 425, 4.7/s | 373, 5.2/s | resize 245, decode 107, blocks 12 |
| PNG 2 MP |  | 96, 21/s | 106, 18.5/s | 120, 16.2/s | resize 63, decode 17, blocks 9 |
| WebP 8 MP | 100 to 200 for 12 MP | 483, 4.1/s | 602, 3.3/s | 568, 3.4/s | decode 296, resize 170, blocks 11 |
| TIFF 6 MP | 50 to 300 | 171, 11.4/s | 192, 10.4/s | 161, 12.2/s | resize 128, decode 24, blocks 10 |
| HEIC 12 MP, one picture | 85 to 211 for tiles | 515, 3.9/s | 719, 2.8/s | 561, 3.7/s | decode 482, resize 14, blocks 13 |
| AVIF 12 MP | 150 to 300 | 436, 4.6/s | 528, 3.8/s | 402, 5.0/s | decode 391, resize 16, blocks 14 |
| JPEG XL 6 MP | 150 to 400 for 12 MP | none | none | none | refused, see below |
| Song with a cover | 50 to 150, libmpv | 9, 188/s | 13, 140/s | 11, 144/s | resize 4, blocks 2, other 2 |
| H.264 1080p | 15 to 25 | 62, 31/s | 77, 25/s | 85, 21/s | decode 49, blocks 7, other 2 |
| H.264 4K | 50 to 90 | 221, 8.9/s | 256, 7.7/s | 300, 6.6/s | decode 204, blocks 9, other 2 |
| HEVC 1080p | 15 to 30 | 66, 29/s | 58, 33/s | 72, 25/s | decode 51, blocks 7, other 4 |
| HEVC 4K | 50 to 110 | 230, 8.5/s | 190, 10.6/s | 209, 9.4/s | decode 211, blocks 9, other 5 |
| AV1 1080p | 15 to 30 | 78, 26/s | 80, 24/s | 100, 17.3/s | decode 62, blocks 8, other 2 |
| AV1 4K | 50 to 100 | 235, 8.3/s | 290, 6.8/s | 357, 5.4/s | decode 216, read 10, blocks 9 |

A second run with the full store takes less than 0.1 ms for each thumbnail at the median, on all three systems. That is the time to hand blocks from memory to an upload that does nothing. The copy to the GPU is measured in document 14. When each thumbnail was still a QOI file that had to be resized, the same step took 3 to 4 ms on Linux and 5 to 7 ms on Windows ([run 52196597507](https://github.com/udaysinh-git/FastMedia/actions/runs/52196597507)).

Where reality differs from the estimates:

- Resizing is the largest surprise. On Linux it takes 245 ms for a 12 MP PNG, 128 ms for a 6 MP TIFF and 170 ms for an 8 MP WebP, more than the decoder for the first two. Changes 7 and 9 of section 8 are worth more for these formats than a faster decoder.
- Films need 2 to 6 times the estimate for FFmpeg, nearly all of it in the decoder. The films here have strong grain. The plainer test films of `ci.yml` take about 20 ms at 1080p on Windows.
- HEIC takes 2.4 to 3.4 times as long as the 211 ms of heifer on one thread, but the file has one large picture and no tiles.
- WebP takes at least 2.4 times the upper estimate, for a picture that is a third smaller. AVIF and PNG are 1.2 to 1.8 times above theirs.
- JPEG of 24 MP is 1.3 to 1.6 times above the upper end of its estimate.
- Reading a JPEG of 24 MP (9.6 MB) from the cache of the system takes 0.5 ms on the best Linux runner and about 5 ms on Windows. The cost of a cold disk is not known yet.

One thread alone makes 7.1 JPEGs of 24 MP per second on Linux, 6.4 on Windows and 5.6 on macOS. Two threads make about twice as many, so nothing is shared that slows them down at this number.

### After the changes to the decoders

[Run 52226502705](https://github.com/udaysinh-git/FastMedia/actions/runs/52226502705) of 28 December 2026 has the same conditions as above and is compared with [run 52211628227](https://github.com/udaysinh-git/FastMedia/actions/runs/52211628227), the last one before the changes. Each cell has the median in ms before and after, as the middle of the two passes. The film decoder was not changed, so the films show how equal the runners were: on Linux within 2 percent, on Windows and macOS mostly within 15 percent, with single outliers. HEIC with tiles is a new file and has no number from before. The new JPEGs carry no camera preview, so that the picture itself is measured. With a preview the first picture takes 3 ms.

| Files | Target | Linux | Windows | macOS | Most of the time on Linux now, ms |
|---|---|---|---|---|---|
| JPEG 24 MP | 45 | 154 to 73 | 161 to 80 | 172 to 85 | decode 46, resize 15, blocks 11 |
| JPEG 12 MP | 25 | 118 to 45 | 119 to 49 | 131 to 54 | decode 23, blocks 11, resize 10 |
| JPEG 12 MP, progressive |  | 254 to 31 | 255 to 31 | 242 to 30 | blocks 11, resize 11, decode 6 |
| JPEG 2 MP | 4 | 50 to 27 | 50 to 27 | 51 to 24 | blocks 11, resize 9, decode 5 |
| PNG 12 MP | 90 | 438 to 166 | 441 to 186 | 367 to 203 | decode 139, resize 14, blocks 11 |
| PNG 2 MP |  | 113 to 75 | 107 to 77 | 114 to 61 | decode 42, resize 20, blocks 11 |
| WebP 8 MP | 90 for 12 MP | 572 to 231 | 603 to 211 | 591 to 266 | decode 204, resize 14, blocks 11 |
| TIFF 6 MP |  | 214 to 74 | 193 to 77 | 190 to 71 | resize 33, decode 24, blocks 10 |
| HEIC 12 MP, one picture |  | 695 to 569 | 879 to 402 | 535 to 509 | decode 521, resize 16, blocks 13 |
| HEIC 12 MP, tiles | 160 | 335 | 197 | 228 | decode 253, resize 31, blocks 14 |
| AVIF 12 MP |  | 572 to 229 | 547 to 304 | 404 to 242 | decode 193, resize 16, blocks 14 |
| JPEG XL 6 MP |  | none to 227 | none to 257 | none to 303 | decode 155, resize 51, blocks 13 |
| H.264 1080p | 25 | 69 to 68 | 76 to 77 | 108 to 113 | decode 53, blocks 8, resize 2 |
| H.264 4K | 90 | 239 to 236 | 255 to 261 | 323 to 315 | decode 220, blocks 8, scale 3 |
| HEVC 1080p | 25 | 75 to 74 | 56 to 62 | 114 to 65 | decode 57, blocks 8, resize 2 |
| HEVC 4K | 90 | 252 to 255 | 180 to 210 | 220 to 244 | decode 236, blocks 8, scale 3 |
| AV1 1080p | 25 | 78 to 76 | 80 to 89 | 101 to 132 | decode 62, blocks 8, resize 2 |
| AV1 4K | 90 | 280 to 276 | 275 to 297 | 357 to 404 | decode 257, blocks 8, scale 3 |

All 23 large files now get a thumbnail on all three systems.

| Change | Effect on Linux, ms |
|---|---|
| Own decoder for reduced JPEGs in `jpeg_small.rs`. It makes 1, 2 or 4 pixels for a block of 8, steps over the other coefficients, and accepts half of the size that was asked for | decode of 24 MP 111 to 46, of 12 MP 63 to 23 |
| Progressive JPEG reads only the first scans | decode of 12 MP 196 to 6 |
| Rows are averaged from bytes in one step while they are read, with tables that are made once | resize for PNG 12 MP 289 to 14 with the decoder 13 slower, TIFF 6 MP 154 to 33, WebP 8 MP 202 to 14 together with FFmpeg |
| The limit is 512 MB in place of 64 MB. The budget of the engine counts twice the picture for decoders that need all of it | 17 of 23 large files work now, and JPEG XL of 6 MP |
| HEIC, AVIF and lossy WebP through the FFmpeg that is shipped, tile by tile, with 4 threads | decode of AVIF 547 to 193, of WebP 350 to 204, of HEIC in one piece 656 to 521 |
| The second kind of BC7 block is tried only above an error of 40 dB, before 45 | blocks 15.5 to 11 at 12 MP |
| Larger bands in the resize of small pictures, and no checksums for PNG | not measured alone |

Tried and taken back: the crate `fearless_simd`, which builds the block encoder and the JPEG decoder for AVX2 too. Blocks took 16.7 ms with it, against 15.5 ms on a runner of the same speed, and the decoder gained nothing.

What this costs: 1/8 of a JPEG and the scaler of FFmpeg average the numbers of the file and not the light, so fine detail with strong contrast can be a little darker than before. Colours of a JPEG with 4:2:0 have half the detail of the brightness when 1/8 is chosen.

Targets that are still missed, on machines that are slower than the one of the targets:

- JPEG 24 MP spends 46 ms in the entropy decoder, which has to walk through 9.6 MB of data.
- PNG spends 139 ms on unpacking, which one thread does from start to end. A decoder that unpacks the whole file at once could be faster and was not tried.
- HEIC in one piece is a file of 6.8 MB, about three times as large as that of a phone. The file with tiles is closer to a phone, with 2.4 MB.
- Films spend nearly all their time in FFmpeg on the grain of the test films. The next section has more.

A fault that the bench found: a photo of more than 8 MB with a camera preview stayed at that preview, because the lane for servers took the job to sharpen it. It is fixed, with a test.

### Films

Nothing around the decoder is left to remove. Of the 68 ms for a film of 1080p in H.264 on Linux, FFmpeg spends 53 on one key frame. Opening and seeking take 1 ms, scaling 1, blocks 8. No full frame is converted, libmpv is not asked first, and one thumbnail is on screen before the other sizes are made. The 20 and 70 ms from the tests of `ci.yml` and the 62 and 221 ms from here differ in the films: the key frames of the bench have 0.9 MB at 1080p and 3.5 MB at 4K with H.264.

The bench has a second set since then, with key frames of 0.3 and 1.2 MB in H.264. That is an estimate of what the bit rate of a phone leaves for one, and no film of a phone was measured. The change is that FFmpeg may use 4 threads for the slices, rows or tiles of the one frame. Median ms without it ([run 52238046867](https://github.com/udaysinh-git/FastMedia/actions/runs/52238046867)) and with it ([run 52238050699](https://github.com/udaysinh-git/FastMedia/actions/runs/52238050699)):

| Film | Target | Linux, small key frames | Linux, large | Windows, small | Windows, large |
|---|---|---|---|---|---|
| HEVC 1080p | 25 | 38 to 26 | 62 to 37 | 42 to 40 | 55 to 44 |
| HEVC 4K | 90 | 125 to 77 | 212 to 123 | 148 to 93 | 153 to 133 |
| H.264 1080p | 25 | 27 to 23 | 58 to 51 | 34 to 36 | 62 to 77 |
| H.264 4K | 90 | 76 to 66 | 201 to 180 | 103 to 94 | 213 to 251 |
| AV1 1080p | 25 | 42 to 36 | 63 to 61 | 57 to 63 | 66 to 94 |
| AV1 4K | 90 | 139 to 118 | 220 to 199 | 167 to 203 | 223 to 298 |

H.264 has one slice in these files, so its numbers show how different the runners were: the second one was up to 14 percent faster on Linux and up to 25 percent slower on Windows. HEVC gains a third to a half of its decode, since x265 writes rows that can be decoded side by side. AV1 gains nothing at these rates, because one tile is read from start to end by one thread. With few bits it does: a 4K frame of 8 KB went from 22 to 11 ms on a desktop.

Two films are made at the same time on the runners, and the engine allows up to 11 on a processor with 16 threads, which was not measured.

### A folder of a thousand pictures

500 JPEGs of 12 MP, of which 150 carry a camera preview, 150 of 24 MP, 150 of 2 MP, 100 HEIC, 60 PNG and 40 WebP, without films and with an empty store. The files are in the cache of the system. The runners have 4 processors, which are 2 cores with two threads each on Linux and Windows. Thumbnails per second:

| State | Linux | Windows | macOS |
|---|---|---|---|
| Before, two threads at once ([run 52238046867](https://github.com/udaysinh-git/FastMedia/actions/runs/52238046867)) | 31 | 32 | 30 |
| Threads for all processors ([run 52238229359](https://github.com/udaysinh-git/FastMedia/actions/runs/52238229359)) | 33, on a slower runner | 46 | not measured |
| Crates for pixels built in one piece, and a new resizer ([run 52249597417](https://github.com/udaysinh-git/FastMedia/actions/runs/52249597417)) | 44 | 61 | 55 |

Runners differ by up to 45 percent, so the pairs within one run say more. Four threads against two gave 33 to 26 on Linux and 46 to 31 on Windows. With the last change, on two Windows runners that decode the same H.264 film in 70 ms:

| Step, seconds of thread time for 1,000 pictures on one thread | Before | After |
|---|---|---|
| Decode | 31.8 | 30.6 |
| Resize | 11.4 | 2.5 |
| Blocks | 9.2 | 2.3 |

What was found:

- No lock holds the threads back. With 4 threads every step gets longer by about the same factor, and the store, its writes and the upload stay below 2 percent.
- The largest loss was in the build. Packages use the profile `dist`, which has no link time optimisation and split each crate into 16 parts. Small functions inside the loops over pixels were then called and not built in. In a test of the parts alone, blocks took 5.6 ms in place of 1.2 and the step from sRGB to linear light 0.98 in place of 0.14. The crates that touch pixels are now built in one piece, and `dist` is as fast as `release` there. All numbers above this section have that loss in them.
- The new resizer works row by row and keeps the rows that one row of the result needs. It takes 1.3 ms where `fast_image_resize` with its window took 2.8, from 500 x 375 to 320 x 240. Results wider than 1024 still use the crate.
- Threads for thumbnails step behind the interface on Windows and Linux, so late frames while scrolling did not increase. On the runners, which also draw in software, the first picture of a folder came up to 0.2 s later with 4 threads, while a full screen of mixed pictures on Windows went from 1.35 to 1.49 s down to 1.10 to 1.24 s, and to 0.89 to 1.11 s with the last change.

HEIC and WebP are 14 percent of the files and take 36 percent of the time that is left on Windows and 47 on Linux. The target of 150 per second for JPEGs of 24 MP is for 8 cores. The runners make 57 to 60 on the 2 cores of Linux and Windows and 39 on macOS. No machine with 8 was measured.

Tried and taken back: unpacking a whole PNG with libdeflate before its rows are read. In a test of the parts, 12 MP took 82 ms in place of 122 with little grain and 114 in place of 132 with much, but 18 in place of 5 for a flat picture. In the bench the decode of the PNG with 12 MP became slower, by 29 percent on Linux and 54 on Windows ([run 52255698708](https://github.com/udaysinh-git/FastMedia/actions/runs/52255698708)), on runners that were 20 to 25 percent slower. The entropy decoder of JPEG was left as it is. It already steps over the coefficients that 1/8 does not need, and those bits still have to be read.

### Files above the limit of 64 MB

Section 1.2 was computed from the code, and it is right. Of 23 large files the same 17 get no thumbnail on all three systems:

- JPEG, progressive: 24 and 48 MP with 4:2:0, 12 and 24 MP with 4:4:4
- HEIC: 6, 12 and 24 MP with 10 bit, 24 MP with 8 bit
- JPEG XL: 12 and 24 MP
- TIFF: 12 and 24 MP with 8 bit, 6 MP with 16 bit
- WebP: 12 MP, lossy and lossless
- PSD and interlaced PNG: 24 MP

These six work: progressive JPEG of 12 MP (4:2:0) and 8 MP (4:4:4), baseline JPEG of 48 MP, TIFF of 8 MP with 8 bit, and PNG of 12 and 24 MP. JPEG XL is worse than computed: the files of 6 MP fail too, where the table says 8 MP. The HEIC files have no embedded picture, so photos of a phone that carry one can still get a thumbnail.

### Not measured

RAW files, PDF, SVG, EXR, 3D models, JPEGs with a camera preview, and a disk without a warm cache. The corpus folder of the CI job has small files of some of these kinds, which say nothing about speed. The targets of section 9 are for a machine with 8 cores, so only a run on the machine of the owner can check them.
