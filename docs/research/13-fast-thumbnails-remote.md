# 13: Fast thumbnails from servers

Research date: 28 December 2026. This covers remote places only: how to fill a grid from a server as fast as the network allows. FastMedia and Wharf were read, and nothing in them was built or run. copyparty facts come from the source of version 1.20.29, the version that CI installs. OpenSSH facts come from the source of 10.0p1, mpv facts from 0.41.0 (FastMedia targets 0.42.0, not compared).

Three labels are used for numbers. "Code" means read in a source file. "Model" means calculated here from round trips and bytes, with the formula given. "Unverified" means nobody has checked it. No time in this file was measured against a server.

Another developer was changing `fm-net/src/{copyparty,http,sftp,access,net,tls,x509}.rs` during this study. The thumbnail, listing and read paths were the same after that change. Line numbers are left out for this reason.

Sizes: S is about an hour for a developer agent, M a session, L several sessions.

## 1. The path today

### From a cell to a picture

1. The folder is listed. `Remote::list` returns only when every entry has arrived, so no thumbnail can start before the last byte of the listing.
2. `engine/thumbs/mod.rs` orders the wanted cells: the screen from the middle outwards, then one screen ahead, then one behind.
3. Each cell takes a slot of the decode threads. There are as many as `general_threads()`: half the logical processors minus one, between 2 and 6. A thread that waits for a server occupies its slot for the whole request. A machine with 8 logical processors therefore has 3 requests on their way, one with 16 has 6.
4. The disk store is asked first when the listing gave size and date. A hit sends no request. This part is right: one listing validates a whole folder.
5. `Storage::open_thumb` gets the bytes, the same thread decodes them, and the result is stored as QOI and uploaded.
6. A cell that scrolls away cancels its job. For HTTP/1.1 the request future is dropped and hyper closes the connection unless the rest can be drained cheaply ([dispatch.rs](https://github.com/hyperium/hyper/blob/v1.8.1/src/proto/h1/dispatch.rs), [conn.rs](https://github.com/hyperium/hyper/blob/v1.8.1/src/proto/h1/conn.rs)). The next request pays for a new connection.

### copyparty

`reqwest` is built without its `http2` and `gzip` features. The pool has no limit and keeps idle connections for the library's default time. HTTP/1.1, `TCP_NODELAY`, no compression.

| Item | What happens (code) | Round trips | Bytes |
| --- | --- | --- | --- |
| Listing | `GET /folder/?ls&dots`, then the whole JSON is parsed | 1, plus slow start | about 100 per file (model), 1 MB for 10,000 |
| Picture over 512 KiB | `GET /file?th=wf3`, always the triple size | 1 | about 96 KB |
| Picture up to 512 KiB | The original is fetched whole | 1 | up to 512 KB |
| Server answers with an SVG, fails or needs over 20 s | The original is fetched whole, up to 200 MB, in requests of 4 MB one after the other | 1 per 4 MB | the file |
| Film, song | Never asked. `folder::media_for` wants a local path, so the cell is marked `Failed` at once | 0 | 0, and no picture |
| PDF, EPUB, other documents | Treated like pictures | as above | as above |
| Comic archive | Read in ranges by the client, although copyparty makes thumbnails of CBZ | several | several blocks |
| Folder cell, when remote folder thumbnails are on | `peek` lists the whole folder, then up to 4 pictures one after the other, at most 8 tries | 5 or more | a listing and 4 thumbnails |

Avoidable cost, in order of size:

- Triple size for every cell. The README of copyparty gives 16 KiB for a normal thumbnail and 96 KiB for a triple one ([thumbnail pregen](https://github.com/9001/copyparty/blob/v1.20.29/README.md#thumbnail-pregen)). A cell in the 128 or 256 bucket needs the 320 tier only, and `th=wf` gives a picture that fits in 320 x 256.
- Triple size also costs the server more. Pillow resizes through a picture of twice the output side and then writes WebP at method 6 ([th_srv.py](https://github.com/9001/copyparty/blob/v1.20.29/copyparty/th_srv.py)). The same steps on one synthetic 24 MP JPEG in memory took about 5 times as long for `wf3` as for `wf` on this machine (2.2 s against 0.44 s). The machine was busy, so use the ratio only.
- Whole originals for small files. Sixty pictures of 300 KB are 18 MB, their thumbnails are 1 MB.
- Three to six requests at a time.
- A thumbnail that the server cannot make starts a download of the original. One folder of large TIFF or PSD files can occupy every slot for minutes.
- No films, although a server with FFmpeg has the pictures.

### SFTP

One SSH connection with one SFTP channel. The read of a range is well pipelined inside one file: 64 reads of 32 KB. The rest is sequential.

| Item | What happens (code) | Round trips | Bytes |
| --- | --- | --- | --- |
| Listing | OPENDIR, then READDIR one at a time until the end | 2 + entries / 100 | about 150 to 200 per entry (unverified) |
| Any picture | OPEN, wait, FSTAT, wait, reads. Again for each 4 MB, with a new OPEN | 3 per 4 MB | the whole file |
| Film, song | none, as above | 0 | no picture |

OpenSSH sends at most 100 names in one answer ([sftp-server.c, process_readdir](https://github.com/openssh/openssh-portable/blob/V_10_0_P1/sftp-server.c)). A folder of 10,000 files needs 102 round trips: 3 s at 30 ms and 10 s at 100 ms, before the first thumbnail begins. A WinSCP user reports 73 s for about 40,000 files at 150 ms ([forum](https://winscp.net/forum/viewtopic.php?p=123114)), which fits 400 round trips.

`JpegDecoder::open` calls `read_whole`, so ranges alone would not help today: the decoder wants the file (bug 183).

Sixty photos of 6 MB are 360 MB. At 100 Mbit/s that is 29 s, whatever the latency.

### Films

The player reads a remote film through `fm-mpv-sys/src/stream.rs` and `BlockFile`. The thumbnail extractor (`fm-video/src/extract.rs`) has an mpv of its own and takes a path, so it cannot open a remote file. `BlockFile` reads 64 KB, then 512 KB, then doubles to 4 MB while the reader goes on, and starts again at 64 KB after a jump. It allows one request per file at a time.

### Tests

The CI server cannot make a thumbnail. `.github/copyparty.sh` installs `copyparty` without Pillow, no step installs FFmpeg for it, and `corpus/a.jpg` has 21 KB, so the client never asks. No test in `crates/fm-net/tests` calls `thumbnail` or `open_thumb`.

## 2. What Wharf does that FastMedia lacks

Paths are below `F:\wharf-target\wharf`.

| Wharf | Where | FastMedia |
| --- | --- | --- |
| A client for thumbnails with 12 connections, separate from films and transfers | `app/.../platform/RemoteThumbnailFetcher.kt` | 3 to 6, shared with everything |
| Normal size (`wf`) for normal tiles, `wf3` only for wide ones | `gallery/GalleryTiles.kt` | `wf3` always |
| Films and songs through `?th` | `CopypartyStorage.thumbnail` | none |
| No thumbnail means an icon. The original is never fetched for a list | `RemoteThumbnailFetcher.kt` | fetches up to 200 MB |
| The bytes from the server are stored as they came, 16 KB each | same | QOI, about 100 KB each (bug 181) |
| 24 rows ahead in lists, 6 rows in the gallery, dropped when left far behind | `ui/common/ThumbnailPrefetch.kt`, `ui/gallery/GalleryGrid.kt` | one screen ahead, nothing during a held key |
| One `?srch` query for the pictures and films of a whole tree, with `res` and `.dur` | `storage/copyparty/.../CopypartyMediaIndex.kt` | none |
| Shapes of tiles from the index, so the grid does not move | `gallery/MediaSizes.kt` | 3:2 until the thumbnail arrives (bug 195) |
| The last gallery is shown at once and refreshed behind | `gallery/GallerySessionCache.kt` | none |
| Known size goes with a read, so no request asks for it | `openStream(..., known)` | present |

Wharf allows only 4 gallery thumbnails at a time for one server (`MediaSizes.kt`, `REMOTE_THUMBNAILS`), and it makes one request per tile. FastMedia can beat it on both counts.

A thumbnail that Wharf asked for as `wf` is in the server's cache under the same name, so both programs help each other when they use the same letters.

## 3. copyparty: everything that matters for a grid

Source files at tag [v1.20.29](https://github.com/9001/copyparty/tree/v1.20.29/copyparty): `th_cli.py`, `th_srv.py`, `httpcli.py`, `sutil.py`, `szip.py`, `u2idx.py`, `httpconn.py`. The API table is in [devnotes.md](https://github.com/9001/copyparty/blob/v1.20.29/docs/devnotes.md#http-api).

### Single thumbnails

- `?th=` takes `j` (JPEG), `w` (WebP) or `x` (JPEG XL), then `f` for uncropped, then `3` for three times the size. `p` is a waveform as PNG for songs. `opus`, `owa`, `caf`, `mp3`, `flac` and `wav` are transcodes of sound.
- The normal box is 320 x 256 (`--th-size`, volflag `thsize`), the triple one 960 x 768. Quality is 40 (`--th-qv`). `--th-crop=fy` or `fn` and `--th-x3=fy` or `fn` override what the client asks. The listing says so: `cfg.dcrop` and `cfg.dth3x`.
- A server without WebP answers `w` with a JPEG. Read the type from the bytes.
- Pictures use rawpy, Pillow, FFmpeg or libvips, in the order of `--th-dec`. Films use FFmpeg and FFprobe: an embedded cover when there is one, otherwise the frame at one third of the length. Songs show their cover, otherwise a spectrogram (`--th-spec-p`).
- A folder answers `GET /folder/?th=wf` with its cover. The names are `folder.png`, `folder.jpg`, `cover.png`, `cover.jpg`. With `-e2d` the index picks a picture for each folder that has any, and the answer is one query. Without a cover the reply is an SVG.
- "No thumbnail" is `200` with `image/svg+xml`. A conversion that failed leaves an empty file, so the SVG then comes at once until the server restarts.
- The result is kept in `.hist/th`, named by folder, file name, date and format. `--th-maxage` is one week of no use, `--th-clean` runs each 12 hours. Changing the thumbnail settings of the server empties the cache.
- Conversions run on `--th-mt` threads, all cores by default, behind one first in, first out queue. Requests for the next screen therefore delay the visible one on a cold server. The client has to hold them back.
- Two clients that ask for the same missing thumbnail wait for one conversion.
- An answer has `Last-Modified` and no `ETag`. `If-Modified-Since` works. FastMedia never needs it, since size and date from the listing name the thumbnail.

### Many thumbnails in one answer

copyparty has no endpoint named batch, and yet it has one. A zip or tar download can replace each file by its thumbnail.

- `GET /folder/?zip&wf&name=&nodot` streams the whole tree below a folder. Do not use it for a grid: it includes all subfolders.
- `POST /folder/?zip&wf` with a multipart form, `act=zip` and `files=` one percent encoded name per line, streams only these files. The web page uses this form for its selection. The devnotes describe a JSON body for the same request. In 1.20.29 `handle_post_json` has no such branch, so use the form.
- `sutil.gfilter` converts with one thread per core and yields in order. The order is the sorted listing, not the order of the request.
- Use zip and not tar. The zip writer sends as soon as it has 16 KB. The tar writer collects 240 KB first (`star.py`, `QFile`), which is 15 thumbnails.
- Zip entries are stored without compression, the local header has the true size, and 16 bytes of descriptor follow the data. A streaming parser needs about 80 lines.
- Write `?zip&wf`, with `zip` empty. With `?zip=wf` the names are in code page 437.
- A file whose thumbnail fails is sent whole, under its own name. A folder of films on a server without FFmpeg would send the films. Only ask for extensions that have given a thumbnail in this session, and drop the connection when a header shows more than 256 KB.
- `a.jpg` and `a.png` both arrive as `a.webp`. Send only one of two names with the same stem in one request.
- The connection closes after the answer (`keepalive = False`). Each batch costs one connection.
- `--no-zip` or `zip_who` can forbid it: status 400, then use single requests. The thumbnail variant came with version 1.9.1 ([changelog](https://github.com/9001/copyparty/blob/v1.20.29/docs/changelog.md)).

### Listing and search

- `?ls&dots` gives `href`, `sz`, `ts` (whole seconds), `ext` and `tags`. With `-e2ts` on the server the tags have `res` (stored width and height, before any turn) and `.dur` (seconds). That is enough to lay out the grid and to print lengths before a single thumbnail arrives. FastMedia parses neither. For JPEG, HEIC and films the picture may be turned by 90 degrees, so correct the shape when the thumbnail is there.
- `cfg.idx` says that search works, `cfg.itag` that tags are indexed. There is no field for thumbnail support. `srvinf` is text for people. Learn support by asking: count successes and SVG answers per extension.
- `POST /?srch` with `{"q": "...", "n": 7999}` returns `rp`, `sz`, `ts` and tags of a whole tree. The server allows 7,999 hits by default (`--srch-hits`), and says `trunc` when there were more. A search that took over 0.7 s makes the next one within 0.7 s fail with 429.
- copyparty compresses none of this. A reverse proxy may.
- `?ls` reads the whole folder before it answers. With `-e2d` it makes at least one query per file. The README says that `-j2` makes listings 4 times faster then, and `--no-dirsz` 30% faster ([performance](https://github.com/9001/copyparty/blob/v1.20.29/README.md#performance)).

### Connections

- HTTP/1.1 only, one thread per connection, 1,024 clients by default (`-nc`). HTTP/2 needs a reverse proxy.
- A new connection must send its first request within 10 s. After that it may be idle for 120 s (`--s-thead`). A connection can be kept warm only by a real request.
- The server handles pipelined requests in sequence, since it reads them from a buffered socket. hyper cannot send them, and RFC 9112 asks clients to be ready to repeat them ([9.3.2](https://www.rfc-editor.org/rfc/rfc9112.html#section-9.3.2)). The zip answer gives the same gain without the risk.
- With its own HTTPS copyparty makes a new TLS context for each connection (`httpconn.py`), so session tickets from one connection should not work on the next (follows from the code, unverified). Every connection then costs a full handshake. 0-RTT is out of reach there. Behind a proxy tickets work and save CPU time. In TLS 1.3 they save a round trip only together with early data, which can be replayed ([RFC 8446, section 8](https://www.rfc-editor.org/rfc/rfc8446.html#section-8)). A `GET` that only reads would tolerate that, but the gain exists only for the first request after a pause.
- The README measures 21,200 requests per second for a small page over TCP on a fast machine. The server is never the limit when its thumbnails exist.
- Mind the bans. More than nine answers with 403 within 2 minutes ban the address for a day (`--ban-403`), and the same holds for 422. Stop asking for a folder after its first 403, and never repeat a 422.

### How its own page does it

One `<img loading="lazy">` per file with `th=w` (or `x`, plus `f` and `3` by setting) and a cache parameter. The browser does the rest, at 6 connections per host for HTTP/1.1. The page uses no batch.

## 4. When the server makes nothing

### Round trips decide the order

| Work | 5 ms | 30 ms | 100 ms |
| --- | --- | --- | --- |
| One round trip for each of 60 files, one after the other | 0.3 s | 1.8 s | 6 s |
| The same, 16 at a time | 20 ms | 120 ms | 400 ms |
| The same, all at once | 5 ms | 30 ms | 100 ms |
| New TCP connection and TLS 1.3 | 10 ms | 60 ms | 200 ms |
| 1 MB on a new connection (10 segments at first, doubling, [RFC 6928](https://www.rfc-editor.org/rfc/rfc6928.html)) | 35 ms | 210 ms | 700 ms |

The first three rows count waiting only (model). At 5 ms bytes and decoding matter. At 30 ms and more, two rules follow: send every request of the screen at once, and never wait for an answer that only confirms what the listing said.

### What to read per format

| Format | First read | Then | Result |
| --- | --- | --- | --- |
| JPEG with EXIF | 64 KB. EXIF lives in one APP1 segment, which cannot be larger ([Exif](https://en.wikipedia.org/wiki/Exif)) | nothing | Usually 160 x 120 |
| JPEG with an MPF index | 64 KB | one range at the offset in the index, often near the end | often 1,440 or 1,920 wide (size unverified, depends on the camera) |
| Progressive JPEG without previews | 64 KB | the first scans, about 10 to 15% of the file (unverified) | an eighth of the size, enough for a grid |
| Baseline JPEG without previews | 64 KB | the whole file | |
| HEIC, AVIF | 64 KB with the `meta` box | the `thmb` item by its `iloc` offset, often within the first read | 320 x 240 reported for iOS 11 files ([libvips 671](https://github.com/libvips/libvips/issues/671)). A user reports newer files without one ([ExifTool forum](https://exiftool.org/forum/index.php?msg=68069)) |
| RAW | 64 to 256 KB with the IFD chain | the embedded JPEG | 1,600 wide or more in most |
| PNG, WebP | the whole file | | No preview inside |

The preview rule matters here. `embedded_thumb` accepts a preview only when its long edge reaches the bucket. An EXIF thumbnail of 160 px serves the 128 bucket and fails for 256. Reading only heads would then change nothing for normal cells. So use two steps: show the 160 px picture at once, slightly soft, and replace it when a better one has come. Mark it as incomplete, so it does not go to the store under the 320 tier.

The better one, in this order: MPF preview, HEIC or RAW preview, then the whole file. Whole files go to a lane that runs only when all heads of the screen are done, and only on a link that measures under 10 ms or for files under 8 MB. Bug 221 and section 3 of `11-remote-and-wharf-parity.md` ask for the same limit.

### Pictures that the server already has

Some servers hold thumbnails as files. One listing or one failed open per folder tells whether they do.

- Synology: `@eaDir/<name>/SYNOPHOTO_THUMB_M.jpg` and `SYNOPHOTO_THUMB_XL.jpg` beside the photo ([Photo Station layout](https://mikeliaohm.github.io/photostation/look-into-synology-photostation)). The folder is visible over SSH. Whether it is visible over SFTP and SMB on the current DSM is unverified.
- Linux desktops: `~/.cache/thumbnails/{normal,large,x-large,xx-large}/<md5 of the file address>.png` with 128, 256, 512 and 1,024 px ([freedesktop.org](https://specifications.freedesktop.org/thumbnail-spec/latest/directory.html)). The PNG holds the date of the original, which has to be compared.

Over SFTP an SSH server can also run a program. One `exec` channel with `vipsthumbnail` or `ffmpeg` that writes all thumbnails of a screen into one stream would turn 360 MB into 1 MB. It runs commands on somebody's server, so it must be off by default, per connection, with the command shown.

### SFTP

- The protocol sets no limit on outstanding requests, and allows them for the same handle ([draft 02, section 6](https://datatracker.ietf.org/doc/html/draft-ietf-secsh-filexfer-02)). The `sftp` program of OpenSSH uses 64.
- READDIR can be sent several times before the first answer comes. With 16 on their way, 10,000 entries need 8 round trips. The end is the first `SSH_FX_EOF`. Test a server that handles one request at a time, such as Apache MINA.
- A small read needs 2 round trips: OPEN, then READ, FSTAT and CLOSE together. The check of size and date stays, and costs nothing extra.
- Sixty files at once are still 2 round trips, plus the bytes. OpenSSH allows many open handles and announces the number through `limits@openssh.com`. Stay at 64 or half of that number.
- `russh` offers 2 MiB of window per channel ([source](https://docs.rs/crate/russh/0.67.1/source/src/client/mod.rs)), so one channel gives at most 20 MB/s at 100 ms. `sftp-server` works on one request at a time, so one slow disk read holds up everything behind it. Use a second channel on the same connection for thumbnails and keep the first one for listing and the open picture. More than 4 should bring nothing on a hard disk (unverified). OpenSSH allows 10 per connection by default.

### Other protocols, for when they come

| Protocol | Listing 10,000 entries | Head of a file | Thumbnails by the server |
| --- | --- | --- | --- |
| WebDAV | one `PROPFIND` with `Depth: 1`. XML, perhaps 500 to 800 bytes per entry (unverified). Parse while it arrives | one ranged GET | none in the protocol. Nextcloud: ask for `nc:has-preview` and the file id in the listing ([docs](https://docs.nextcloud.com/server/latest/developer_manual/client_apis/WebDAV/basic.html)), then `GET /index.php/core/preview?fileId=..&x=320&y=320&a=1&mimeFallback=0` ([source](https://github.com/nextcloud/server/blob/master/core/Controller/PreviewController.php)) |
| SMB 2 and 3 | a few QUERY_DIRECTORY requests with large buffers | CREATE, READ and CLOSE as one compound message, 1 round trip ([MS-SMB2 3.2.4.1.4](https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-smb2/fa6687f5-99d4-4c9b-ba2e-a770310225e0)). A server may refuse a compound that needs to wait | none, see Synology above |
| S3 | 10 pages of 1,000 in sequence ([API](https://docs.aws.amazon.com/AmazonS3/latest/API/API_ListObjectsV2.html)). Show each page | ranged GET, 32 to 64 at a time. First byte after 100 to 200 ms on AWS ([guide](https://docs.aws.amazon.com/AmazonS3/latest/userguide/optimizing-performance.html)), at least 5,500 GET per second and prefix | only with a function that the owner sets up |
| FTP | `MLSD`, one data connection | `REST` and `RETR` on a new data connection, then abort. 3 or more round trips and a lost connection. Pool of 3 | none |
| Dropbox | pages | | `get_thumbnail_batch`, up to 25 per request, files up to 20 MB ([spec](https://github.com/dropbox/dropbox-api-spec/blob/main/files.stone), the 25 from third party documentation) |
| Google Drive | pages with chosen fields | | `thumbnailLink` in the listing, valid for hours ([files](https://developers.google.com/workspace/drive/api/reference/rest/v3/files)) |
| OneDrive | pages | | `$expand=thumbnails` in the listing ([Graph](https://learn.microsoft.com/en-us/graph/api/driveitem-list-thumbnails)) |
| rclone | `operations/list` | ranged GET | no thumbnail call was found in its `rc` list (unverified) |

### Films

What one frame costs (model, sizes unverified):

| File | Index | Requests | Bytes read |
| --- | --- | --- | --- |
| Phone clip, 4K, 30 s, index at the end | tens of KB | head, end, frame: 3 jumps | 64 KB + 64 KB + 0.5 to 1.6 MB |
| Film, 1080p, 2 h, MP4 with index in front | 2 to 4 MB, one table entry per frame and sound packet | head, growing reads, 1 jump | 4 to 5 MB |
| Film, MKV, 4K | about 100 KB of cues at the end | head, cues, frame: 3 jumps | 1 to 3 MB |
| AVI, TS, MKV without cues | none | search by guessing | several MB, sometimes much more |

- mpv skips `avformat_find_stream_info` for MP4 and Matroska, reads MKV with a demuxer of its own, and fetches the cues only when it has to jump ([demux_lavf.c](https://github.com/mpv-player/mpv/blob/v0.41.0/demux/demux_lavf.c), [demux_mkv.c](https://github.com/mpv-player/mpv/blob/v0.41.0/demux/demux_mkv.c)). `cache=no` and `demuxer-readahead-secs=0` are set already.
- For the other formats FFmpeg analyses up to 5 MB ([options_table.h](https://github.com/FFmpeg/FFmpeg/blob/n8.0/libavformat/options_table.h)). `demuxer-lavf-probesize=1000000` and `demuxer-lavf-analyzeduration=0.5` cap that. A few TS files may then show nothing, and get one more try without the caps.
- `demuxer-mkv-probe-start-time=no` and `demuxer-mkv-subtitle-preroll=no` save a jump and some reading ([manual](https://github.com/mpv-player/mpv/blob/v0.41.0/DOCS/man/options.rst)).
- The larger saving comes from planning. Read the first 256 KB and the last 256 KB in parallel. Parse `stss`, `stsz`, `stco` and `stsc`, or the MKV cues, with a small parser. Request the exact range of the key frame. Then start mpv on a `BlockFile` that holds all of it. That is 2 round trips instead of 6 to 10, and nothing is read past the frame.
- A front index of 3 MB cannot be avoided for a long film: mpv reads all of it. Take the frame at the start of the film when the index is over 1 MB and the link measures under 20 Mbit/s.
- Limits for one automatic film thumbnail without server help: 8 MB and 5 s. After that the cell keeps its icon and a play mark.

### What the fastest galleries do

| Program | Method | Useful for a client alone |
| --- | --- | --- |
| Immich | Makes a blurred hash, a small WebP and a large preview when a file is added ([settings](https://docs.immich.app/administration/system-settings)). The hash comes with the listing of the timeline ([API](https://immich.app/docs/api/get-time-bucket)) | Keep the mean colour or a small hash with our stored listing. It helps on the second visit only |
| PhotoPrism | Sizes up to 720 px are made while indexing ([sizes](https://docs.photoprism.app/developer-guide/media/thumbnails/)) | `th-pregen` on copyparty is the same idea |
| Google Photos | Placeholders keep the layout, tiny pictures load up to five screens ahead (from a second hand summary of [the team's article](https://medium.com/google-design/45b714dfbed1), which could not be opened) | Two sizes, and reach ahead by scroll speed |
| Plex | One file with many small frames per film (BIF), made on the server over hours ([support](https://support.plex.tv/articles/202197528-video-preview-thumbnails/)) | The zip answer is our version of one file with many pictures |
| Infuse | Makes previews on the fly. A user reports 1 to 3 s for large films ([forum](https://community.firecore.com/t/plex-video-preview-thumbnails/51965)) | The figure to beat for films without server help |
| Kodi | A setting to extract thumbnails from films ([wiki](https://kodi.wiki/view/Settings/Media/Videos)) | nothing new |

Synology Photos was not studied beyond the files it leaves on the disk.

## 5. Changes, ranked by gain

| # | Change | Where | Expected gain | Risk | Size |
| --- | --- | --- | --- | --- | --- |
| 1 | Ask for `th=wf` when the bucket is 128 or 256, `wf3` for 512 and 640. Ask for every file above 24 KB | `fm-net/copyparty.rs`, `fm-vfs/remote.rs` | 6 times fewer bytes (96 to 16 KiB), about 5 times less work for a cold server. For small files 300 KB becomes 16 KB | A server with `th3x: fy` still sends the triple size | S |
| 2 | A network lane of its own: 16 requests to one HTTP server, apart from the decode threads | new `fm-engine/thumbs/fetch.rs`, `thumbs/{mod,job}.rs`, `runtime.rs` | 60 thumbnails at 100 ms take 4 rounds instead of 10 to 20: 0.4 s instead of 1 to 2 s | A slow disk on a cold server. See the hold back rule in section 6 | M |
| 3 | Thumbnails of films, songs, documents, comics and folders from the server | `thumbs/{mod,folder,job}.rs`, `copyparty.rs` | From none to one request each. A folder cell falls from 5 requests to 1 | Without FFmpeg the server says no, then the icon stays | S after 2 |
| 4 | Never fetch an original because a server thumbnail failed, except up to 2 MB. Remember "no" per extension | `fm-vfs/remote.rs` | Removes the worst case: up to 200 MB per cell and blocked slots | A picture type that only we can decode shows an icon. A click still opens it | S |
| 5 | Listings kept on disk and shown at once, checked behind with one request | new `fm-vfs/listings.rs`, `engine/core/sets.rs` | A folder seen before is complete in under 100 ms at any latency, and works offline | Shows a deleted file for a moment | M |
| 6 | Heads of files over SFTP: 64 KB, all of the screen at once, 2 round trips | `sftp.rs`, new `fm-decode/head.rs`, `thumbs/head.rs` | 60 photos: 4 MB instead of 360 MB, 0.5 s instead of 29 s at 100 Mbit/s | 160 px is soft in a normal cell until step two | M |
| 7 | READDIR in a window of 16, and pages to the grid as they come | `sftp.rs`, `fm-vfs/remote.rs` | 10,000 entries: 3 s to 0.3 s at 30 ms, 10 s to 1 s at 100 ms. First rows after 3 round trips | Servers that dislike it. Fall back to 1 after an error | S |
| 8 | Zip answers for the screens ahead and for whole folders | `copyparty.rs`, new `fm-net/zip_stream.rs` | 1,000 thumbnails at 100 ms and 100 Mbit/s: about 2 s instead of 6 s | Originals in the stream, see section 3 | M |
| 9 | Do not cancel a small request that is on its way. Take waiting ones out of the queue. Store what arrives | `thumbs/fetch.rs` | Saves a handshake (1 to 2 round trips) for each cancelled cell while scrolling | A few KB wasted | S, part of 2 |
| 10 | Order and limits per server: listing and the opened picture first, then the screen, then ahead | `thumbs/fetch.rs`, `fm-net` | An opened picture no longer waits behind thumbnails (bug 222) | | S, part of 2 |
| 11 | Frames of remote films with a planned read | `fm-video/extract.rs`, `fm-vfs/remote/blocks.rs` | First film thumbnails on SFTP. About 2 MB and 4 round trips each (model) | Rare containers | L |
| 12 | Read `res` and `.dur` from the listing | `copyparty.rs`, `fm-vfs/storage.rs`, store of the set | Final layout and film lengths with the listing, no request | Turned pictures, corrected later | S |
| 13 | Keep the bytes of the server in the store as they are | `fm-cache/thumbs.rs` | 16 KB instead of about 100 KB per entry, no second encoding | Belongs to the cache study | S |
| 14 | Prepare a folder when the pointer rests on it for 100 ms or it is selected: listing, then the first screen | `thumbs/fetch.rs`, `browser/` | Hides 1 to 3 round trips. At 30 ms often all of them | Extra requests, limit to one folder at a time | S |
| 15 | `http2` and `gzip` features of reqwest, gzip only on listings | `Cargo.toml`, `http.rs` | Only behind a proxy: one connection for all requests, cancelling without losing it, and a listing of 1 MB in perhaps 150 KB | One lost packet stalls all streams of a connection. The README of copyparty warns of slower uploads over HTTP/2 | S |
| 16 | Files that a NAS or desktop made: `@eaDir`, `~/.cache/thumbnails` | new `fm-net/found_thumbs.rs` | Full 320 px thumbnails over SFTP and SMB for one small read each | Layouts change | M |
| 17 | Thumbnails by a program on the SSH server | `sftp.rs` | 1 MB instead of 360 MB for a screen | Runs commands. Off by default | L |

## 6. The request pattern

### copyparty

Order of events when a folder opens:

1. Show the stored listing and the stored thumbnails. Send `GET /<folder>/?ls&dots` with the `pw` header or Basic login.
2. While the listing is on its way, open 7 more connections if fewer than 8 are idle. Each needs a real request: use the thumbnails of the stored listing that are missing, or `HEAD /<folder>/?ls` on servers with a round trip above 20 ms.
3. Screen: `GET /<folder>/<name>?th=wf`, 16 at a time, in the order of `wanted_thumbs`. For buckets of 512 and 640 the query is `th=wf3`. Show `wf` first when it is in the store.
4. Folders: `GET /<folder>/<sub>/?th=wf`.
5. Ahead: `POST /<folder>/?zip&wf`, multipart form with `act=zip` and `files=<names>`, 32 to 64 names, at most 2 at a time. Pictures and films in separate requests, so that one slow film does not hold up pictures.
6. The rest of the folder with the same request, up to 2,000 files, when nothing else has run for 1 s. Then the first screen of each visible subfolder. Not on a metered network.

Limits for one server:

| Class | At the same time | Notes |
| --- | --- | --- |
| Listing, opened picture, film | no limit | never waits. While one of them transfers, "ahead" stops and "screen" drops to 4 |
| Screen, pictures | 16 | 24 when the measured round trip is above 60 ms |
| Screen, films and songs | 4 | A film can take seconds on a cold server |
| Ahead, zip | 2 | |

Hold back on a cold server. Keep a running median of the time to the first byte. When it is more than 50 ms above the round trip, the server is making thumbnails. Then send no requests for later screens until the screen is done, and allow one zip of 16 names after that. Its queue is first in, first out, so this protects the visible rows.

Fallbacks:

| Answer | Do |
| --- | --- |
| `image/webp`, `image/jpeg`, `image/png` | Decode by content, store under size and date of the listing |
| `image/svg+xml` for a picture up to 2 MB | Fetch the original, decode here |
| `image/svg+xml` for anything else | Icon. After 3 for one extension without a success, stop asking for this extension in this session. Ask again after a refresh |
| No answer in 20 s | Icon, slot free, ask once more after 60 s. The server finishes the work and keeps the result |
| 403 | Stop for this folder. Never repeat, nine of them ban the address |
| 400 for a zip | No zip on this server in this session, single requests |
| Zip entry over 256 KB or with the original name and size | Close the connection, ask for the remaining names one by one |
| 404 | List again |
| 429 | Wait as told, halve the limits |

The whole tree in one query, for a gallery of all subfolders: `POST /?srch` with the query of `MediaQueries.under` in Wharf, when `cfg.idx` is true. The thumbnails then follow the same steps, grouped by folder for the zip form.

### SFTP

1. OPENDIR, then 16 READDIR at a time. Publish every answer.
2. Screen: for each picture OPEN on the thumbnail channel. After the handle comes, send FSTAT, READ of 0 to 32 KB, READ of 32 to 64 KB and CLOSE together. 64 files at a time. The size and date from FSTAT must match the listing.
3. Show the preview from the head. When it is smaller than the bucket, mark it as a first step.
4. When all heads of the screen are done: MPF, HEIC and RAW previews with one range each, 16 at a time.
5. Whole files under 8 MB, 4 at a time, on a link under 10 ms. Otherwise only the selected item.
6. Films: planned read of section 4, one at a time, only when the user allows it (`remote.video_thumbs`).
7. The open picture and the listing use the first channel. The thumbnail channel stops sending new requests while they run.

### Cache rules

- Key: place, path, size, date in seconds, tier. With an ETag from the listing (S3, WebDAV), use it in place of the date.
- One listing validates everything. No request per file on reopening.
- Keep listings for the 2,000 folders used last, about 40 bytes per entry beside the name. They count to the thumbnail limit.
- Thumbnails that came from a server are kept as received. At 16 KB, 1 GB holds about 60,000.
- "Do not cache this place" also covers listings and thumbnails.
- The marks for a missing thumbnail are kept in memory only.

## 7. Targets

Assumptions: folder of 500 photos of 24 MP, cells of 256 px, 60 cells on screen, 100 Mbit/s, client with 8 cores. "Server has them" means `.hist/th` is filled. Times run from the click to the pixels.

Model for copyparty: listing 1 to 2 round trips and 20 ms, 1 round trip for new connections, 4 rounds of 16, 1 MB at line speed, 20 ms for decoding and upload.

| Case | 1 ms: first row / 60 | 30 ms: first row / 60 | 100 ms: first row / 60 |
| --- | --- | --- | --- |
| Folder seen before, local cache | 50 / 100 ms | 50 / 100 ms | 50 / 100 ms |
| copyparty, server has them, client cold | 80 / 250 ms | 200 / 400 ms | 500 / 1,000 ms |
| copyparty, server cold | 1 conversion + 80 ms / 60 conversions divided by its cores + 250 ms | the same + 400 ms | the same + 1,000 ms |
| SFTP, first step from EXIF | 100 / 500 ms | 300 / 800 ms | 800 / 1,800 ms |
| Today by the same model, copyparty with 6 threads | 0.15 / 0.7 s | 0.25 / 1.2 s | 0.7 / 3 s |
| Today, SFTP | 4 / 29 s | 4 / 29 s | 5 / 30 s |

A second model for scrolling: at 5 rows of 8 cells per second, 40 thumbnails per second are needed. Sixteen connections deliver 160 per second at 100 ms. After the first screen nobody should see an empty cell on any of the three links when the server has its thumbnails.

Listing 10,000 entries, last row in the grid: copyparty 0.5 s at 1 ms, 0.8 s at 30 ms, 1.4 s at 100 ms. SFTP 0.3, 0.6 and 1.3 s. First rows on SFTP after 3 round trips.

### Measuring it in CI

Counting comes first, since shared runners are slow and vary. Put a small TCP proxy in Rust into `fm-testkit`: it delays both directions, counts connections, requests and bytes, and works on Windows and macOS too. Tests assert the counts. A second job on Linux measures time.

Server setup, on top of `.github/servers.sh`:

- `pip install copyparty==1.20.29 Pillow`, `apt-get install ffmpeg`. Without these the server cannot make a thumbnail.
- Make 500 JPEG files of 24 MP with EXIF thumbnails and 10 MP4 files with FFmpeg during the job. Cache them by the hash of the script.
- Two runs: after `curl` has filled the server's cache with `wf`, and with `.hist/th` removed.

Delay on the loopback device. Each packet passes it once per direction, so half the round trip goes in:

```sh
sudo ip link set lo mtu 1500          # the default of 65536 hides slow start
sudo tc qdisc add dev lo root netem delay 15ms rate 100mbit limit 10000
# run the benchmark
sudo tc qdisc del dev lo root
sudo ip link set lo mtu 65536
```

The rate limit covers both directions together on this device. Use a network namespace with a `veth` pair if that disturbs the numbers.

`fm-bench` gets a mode `remote-grid <url> --cells 60`. It drives the engine without a window and prints JSON: `listed_ms`, `first_row_ms`, `screen_ms`, `requests`, `connections`, `bytes`, `largest_answer`. Five runs, the median counts. A pull request fails when a count rises, or when a time exceeds twice its target. The job keeps the JSON as an artifact.

## 8. What the owner can do on the copyparty server

No step is needed for FastMedia to work. Section 9 assumes none of them. The options were tried on copyparty 1.20.29 in CI, except where a line says otherwise.

- [ ] Install Pillow and FFmpeg with FFprobe on the server. Without FFmpeg there are no film thumbnails. These two alone gave thumbnails for JPEG, PNG, WebP, TIFF, PSD, MP4 and MP3, and none for CR2 and DNG. For raw files add `rawpy`, for HEIC `pillow-heif` or libvips (none of these was tried). The server prints what it has found at its start, in the line `optional-dependencies`. According to its docs, the official docker images leave HEVC and HEIC out. An FFmpeg without WebP, such as the one of Homebrew, is enough: the server makes JPEG files for films after the first one has failed, and FastMedia asks a second time.
- [ ] Put `hist: /path/on/an/ssd` in `[global]`. Each volume gets a folder in it, and thumbnails and the index then come from the SSD. This is the largest gain for a server with hard disks.
- [ ] Keep thumbnails for good: `th-maxage: 123456789`. The default removes them after a week without use. Space: 16 KiB for each `wf`.
- [ ] Make them before anybody asks: `th-pregen: wf`, or the volflag `th_pregen: wf` for photo volumes only. Needs 1.20.13 or newer. It runs at each start, after the index is ready, and covers films, songs and folders too. For new files in between, a nightly `curl` of `/<folder>/?zip&wf` to `/dev/null` does the same. Add `wf3` only when large cells are common, it costs 96 KiB each.
- [ ] Do not set `th-crop: fy` or `th-x3: fy`. Leave `th-size` at 320x256. The defaults are right.
- [ ] Turn on the index: `e2dsa` and `e2ts`. Folders without a cover file get a picture from it, and search over a whole tree needs it. Tags need FFprobe or Mutagen. The listing then has the size of each picture (`res`), which FastMedia does not read yet.
- [ ] If listings are slow with the index, try `-j2`, and `no-dirsz`.
- [ ] Leave `th-mt` at all cores, unless the machine has other work.
- [ ] Do not set `no-zip`, and leave `zip-who` at its default, which lets everybody download who can read. FastMedia fetches the screens ahead through it.
- [ ] Over the internet, use a reverse proxy with TLS and a unix socket for session tickets and compressed listings. On the LAN connect directly.

## 9. Build batches

In order of gain. Paths are short: `net` is `crates/fm-net/src`, `vfs` is `crates/fm-vfs/src`, `engine` is `crates/fm-engine/src`. Each file belongs to one batch. The seams below land first as empty functions in one small commit (S), so batches 1 to 6 can start together:

```rust
// vfs/storage.rs, with defaults that say `Unsupported`
fn server_thumb(&self, path: &VPath, kind: MediaKind, edge: u32, cancel: &Cancel) -> Result<Bytes, VfsError>;
fn server_thumbs(&self, folder: &VPath, names: &[Name], edge: u32, cancel: &Cancel,
    each: &mut dyn FnMut(usize, Bytes)) -> Result<(), VfsError>;
fn heads(&self, files: &[(VPath, Version)], len: u32, cancel: &Cancel,
    each: &mut dyn FnMut(usize, Result<Bytes, VfsError>));
// fm-decode/head.rs
pub fn from_head(name: &str, head: &[u8], size: u64) -> Head; // Picture, Need(Range), Nothing
```

That commit also adds the calls in `engine/job.rs` (`Outside`) and `vfs/remote.rs`.

T0. Measuring (M). Owns `.github/{copyparty.sh,servers.sh}`, `.github/workflows/ci.yml`, `crates/fm-testkit/src/slow_proxy.rs`, `crates/fm-bench/`. Do this beside T1, so that every later batch has a number before and after.
- Check: the job prints `screen_ms`, `requests` and `bytes` for copyparty and SFTP at 1, 30 and 100 ms.
- Check: five runs on one commit give the same request count, and medians within 15% of each other.

T1. Right size, right answer (S to M). Owns `net/copyparty.rs`, `net/http.rs`, `net/zip_stream.rs`. Changes 1, 8, 12, 15, the server part of 3 and the fallback table. The size limits of 1 and 4 sit in `vfs/remote.rs`, which the seam commit sets.
- Check: 60 photos at 256 px cost at most 61 requests and 1.5 MB, and 0 requests for an original.
- Check: 1,000 names through the zip form at 100 ms and 100 Mbit/s arrive in under 3 s. A folder with a 50 MB film on a server without FFmpeg reads under 1 MB.

T2. Network lane (M). Owns `engine/thumbs/{mod,job,folder,fetch}.rs`, `engine/{runtime,media_thumbs,policy}.rs`. Changes 2, 3, 4, 9, 10, 14. Films, songs and folders ask `server_thumb` first.
- Check: at 100 ms with a filled server cache, 60 thumbnails are on screen within 1,000 ms, and at 30 ms within 400 ms.
- Check: a photo opened while 200 thumbnails wait arrives at most 20% later than on an idle connection. Scrolling through 2,000 cells opens at most 24 connections.

T3. SFTP in windows (M). Owns `net/sftp.rs`. Changes 7 and the reading part of 6, with a second channel for thumbnails.
- Check: 10,000 entries at 100 ms are listed in under 1.5 s, with the first 100 within 400 ms.
- Check: `heads` for 60 files at 100 ms ends within 2 round trips plus transfer, reads at most 64 KB per file, and leaves no handle open.

T4. Stored listings (M). Owns `vfs/listings.rs`, `engine/core/sets.rs`, `engine/remotes.rs`. Change 5. The same work is R5 in `11-remote-and-wharf-parity.md`, build it once.
- Check: a folder of 500 seen before shows 60 thumbnails within 100 ms at 100 ms latency, with exactly 1 request.
- Check: the same with the server stopped. A file changed on the server is replaced within 2 round trips.

T5. Pictures from heads (M). Owns `fm-decode/src/head.rs`, `fm-decode/src/mpf.rs`, `engine/thumbs/head.rs`. The decode part of change 6: EXIF, MPF, HEIC, RAW, and the two steps on screen. T2 calls it.
- Check: over SFTP at 30 ms, 60 photos of 24 MP show a picture within 800 ms and read under 5 MB in total.
- Check: no 160 px picture is stored under the 320 tier. 500 damaged heads give 0 panics.

T6. Remote film frames (L). Owns `fm-video/src/{extract,index}.rs`, `fm-shell/src/media_thumbs.rs`, `vfs/remote/blocks.rs`. Change 11. `BlockFile` gets `prefetch(ranges)` with several requests at a time.
- Check: a 1080p MP4 of 60 s with the index at the end needs at most 4 round trips and 3 MB, a 4K MKV with cues at most 5 MB.
- Check: at 30 ms the first film thumbnail over SFTP appears within 1,500 ms, and a film in the player starts no later than before.

T7. Thumbnails that a server left on disk (M, optional). Owns `net/found_thumbs.rs`. Change 16. Needs somebody with a Synology to confirm the layout first.
- Check: a folder with `@eaDir` costs 1 extra listing and 60 reads of under 40 KB.
- Check: a folder without it costs at most 1 extra round trip per folder and session.

Change 13 belongs to the cache batches of the parallel study, and change 17 waits for a decision of the owner.

Overlaps to settle: R4 in `11-remote-and-wharf-parity.md` (thumbnails without a server) is covered by T2, T3 and T5. R3 there also owns `blocks.rs`, so T6 has to follow it. The certificate work in `fm-net` has to be merged before T1 starts.

## 10. Not verified

- The gains in section 5 are calculated from code, round trips and published sizes.
- The zip form with thumbnails on versions before 1.20.29.
- Whether an account behind a file key or folder key may use it: the code refuses a selection with folder keys.
- 16 READDIR on one handle against servers other than OpenSSH.
- Sizes of MPF, RAW and HEIC previews per camera, and of key frames and indexes per film.
- `@eaDir` over SFTP on the current DSM. The sources describe SSH access and an older Photo Station.
- Synology Photos and the full Google Photos article.

## Measured

From CI on 28 December 2026: copyparty 1.20.29 with Pillow and FFmpeg, 200 photos of 6 MP, cells of 320 px, 60 on screen. Client, server and proxy share a runner with 4 cores. The proxy of `fm-testkit` adds the round trip, and one more for each new connection. It does not limit the bandwidth and has no slow start. Each number is the median of 5 runs with an empty store, from the click to the pixels on the uploader, without a GPU. The program was built with the `dist` profile on Linux.

| Case | First row | Target | 60 thumbnails | Target |
| --- | --- | --- | --- | --- |
| copyparty has them, 1 ms | 108 ms | 80 ms | 352 ms | 250 ms |
| copyparty has them, 30 ms | 209 ms | 200 ms | 464 ms | 400 ms |
| copyparty has them, 100 ms | 486 ms | 500 ms | 934 ms | 1,000 ms |
| SFTP, camera previews, 30 ms, 1 run | 181 ms | 300 ms | 410 ms | 800 ms |
| SFTP, camera previews, 100 ms, 1 run | 533 ms | 800 ms | 1,180 ms | 1,800 ms |

- The SFTP times are for a folder on an open connection. Connecting and logging in takes about 0.5 s at 30 ms and 1.4 s at 100 ms on top.
- 10,000 names over SFTP: 41 ms at 1 ms and 348 ms at 30 ms, on an open connection.
- Two screens further down at 100 ms: 7 ms for 60 thumbnails. The bulk route had put them into the store.
- One screen of copyparty takes 60 requests for its cells and about 20 for the screen after it, over 16 connections, and 240 to 270 KB.
- A server that has to make the thumbnails first needs 170 ms for one and 2.3 s for 60, without a round trip in between. That is `--bench-thumbs` in `bench.yml`, with 16 at once and the `dist` profile. With the thumbnails there, the same command makes 200 in 1.0 s. Photos of 24 MP will take longer.
- What is missing at 1 and 30 ms is work of the processor. Turning pixels into BC7 blocks takes the largest part, and 16 jobs wait for 4 cores that the server uses too.

The bulk route works as section 3 says, with these details from the real server:

- The ZIP file is stored without compression, in the order of the listing. Names that do not exist are left out.
- A file without a thumbnail comes whole under its own name: `broken.jpg` with 11 bytes, a film of 50 MB with all of them. FastMedia stops at 256 KB for one entry, and asks only for extensions of which the server has already made a thumbnail.
- The thumbnail of `turned.webp` has the name of the file itself, so WebP files are fetched one by one.
- A file that the account may not read gives an icon with the text `e403` and status 200, and no 403.

The tests are `crates/fm-engine/tests/remote_thumbs.rs` and `crates/fm-net/tests/thumbs.rs`, and `.github/thumbs.sh` starts the server. They print their numbers with the word `MEASURED` in the job of each system, there from a program without optimization, which is 2 to 3 times slower. `fastmedia --bench-thumbs` also takes the address of a folder on a server.
