# Remote and cloud storage

Research date: 27 December 2026. Crate versions and dates come from the crates.io API on that day. Nothing here was compiled or run, so every statement about speed, build time or binary size is either quoted from a source or marked unverified.

## Recommendation in short

1. Ship copyparty and SFTP first. Follow with WebDAV, SMB, S3, then FTP/FTPS.
2. Write one storage trait owned by FastMedia. Put a small client per protocol behind it. Keep Apache OpenDAL in reserve for cloud drives.
3. Feed libmpv through its stream callback API. Keep a loopback HTTP server as the fallback for a player that only accepts URLs.
4. Offer Google Drive, OneDrive and Dropbox through a copy of rclone the user already has, before registering any OAuth app.
5. Leave the transfer queue out of the first version. Include "save a copy" with progress and cancel.

SMB shares need no protocol code to be usable on day one: a share the OS has mounted, or a `\\server\share` path on Windows, opens as a local folder.

## What Wharf does

Wharf paths below are relative to `F:\wharf-target\wharf`. `core/` means `core/src/main/kotlin/com/kurolabs/wharf/core/`, and `storage/<name>/` means that module's main source folder.

### Status of each protocol in Wharf

From `README.md` and `ROADMAP.md`:

| Protocol | Library | State |
| --- | --- | --- |
| copyparty | own client on OkHttp | Tested against a real server. Needs copyparty 1.6.0 or newer |
| WebDAV | own client on OkHttp | Basic and Digest login. Tested live against copyparty only |
| FTP and FTPS | Apache Commons Net | Explicit and implicit TLS. Servers that demand TLS session reuse on the data connection (the vsftpd default) do not work |
| SFTP | sshj | Password or key login, host key approval |
| SMB 2 and 3 | smbj | Written, never run against a real server |
| S3 compatible | own SigV4 signing on OkHttp | Tested against SeaweedFS only |

Planned and unbuilt: Nextcloud extras, NFS, Google Drive (`docs/LIBRARY_PLAN.md`).

### How a place is modelled

- A place is a saved connection. `core/connection/ConnectionStore.kt` defines `SavedConnection` with an id, a type id, a name, plain settings, a list position and dates. Secrets are held apart and fetched by a separate call.
- Each protocol is one `ConnectionType` object (`core/connection/ConnectionType.kt`). It lists its form fields, validates them, can suggest an mDNS service type such as `_smb._tcp`, and builds the storage. The add and edit screen is generated from the field list, so a new protocol needs no new screen.
- `createStorage` may not touch the network. The first real call connects, so an offline server shows up as an error in the browser.
- `core/storage/StorageRegistry.kt` builds a storage on first use, caches it, and drops it when the connection is edited or a new certificate is trusted.
- A path is a connection id plus a slash path (`core/storage/StoragePath.kt`). An `Entry` has path, folder flag, size and modification time (`core/storage/Entry.kt`).

### The storage interface

`core/storage/Storage.kt` has `list`, `stat`, `exists`, `openRead(path, offset)`, `write`, `mkdir`, `delete`, `move` and `copy`. Every failure is a `StorageException` subtype: not found, already exists, no permission, offline, auth failed, unknown host key, changed host key, untrusted certificate, no space, busy and so on (`core/storage/StorageException.kt`).

Optional features are extra interfaces announced by a capability set (`core/storage/Capability.kt`): range read, server side copy, resumable upload, search, thumbnails, shares, unpost, folder archive download, folder permissions. The UI hides what a connection cannot do.

`core/storage/StreamingStorage.kt` adds two things for players:

- `openStream(path, offset, length, known)`. The caller passes the entry it already has, so the storage skips its own size lookup.
- `reopenCostBytes`, the number of bytes worth reading and discarding before a new open is cheaper. Values in the code: copyparty, WebDAV and S3 512 KiB, SMB 1 MiB, SFTP 4 MiB, FTP 16 MiB.

### Streaming and seeking

- `core/storage/RangedSource.kt` reads over HTTP as a series of bounded ranges. The first range at offset 0 is 64 KiB, the next 512 KiB, and each one after that doubles up to 4 MiB. A bounded range ends cleanly, so the connection returns to the pool after a seek. An abandoned open-ended range would force the client to drop the connection.
- `media/loopback/.../LoopbackServer.kt` is an HTTP server on 127.0.0.1 with a random port and a random token in the URL. libmpv plays from it. It keeps the first 2 MiB of a file, takes over a still-open read when the player seeks a little ahead, and holds costly reads open for 5 seconds in case the player comes back.
- `media/mpv/.../MpvConfig.kt` and `MpvOptions.kt` set 150 MiB of read ahead, 50 MiB kept behind, a 4 MiB stream buffer and a 2 second refill before playback resumes. Protocols where opening is costly get 250 MiB and 120 MiB.
- SFTP keeps 64 reads in flight for media (`storage/sftp/.../SftpStorage.kt`). SMB keeps 4 (`storage/smb/.../SmbStorage.kt`).

A lesson from `docs/MEDIA_PLAN.md`: MKV files lagged because every range request first downloaded the whole parent folder listing to learn the file size, then opened a new connection. mpv jumps around an MKV more than an MP4, so MKV paid many times over. The fix was to carry the known size with the request and reuse connections.

### Caches and prefetch

- Originals go to their own disk cache, 2% of the disk held between 100 and 400 MB (`app/.../ui/settings/OriginalCacheArea.kt`). Thumbnails have a separate cache, so a few big photos cannot push out thousands of thumbnails.
- The key for an original is connection, path, size and modification time (`app/.../ui/viewer/image/OriginalCache.kt`). A file with an unknown date is not cached. One file may take at most an eighth of the cache.
- The page on screen and the prefetcher share one download per file. A download nobody waits for is cancelled after 300 ms, which covers the moment a swipe hands a file from the prefetcher to the page.
- `app/.../ui/viewer/image/FetchAhead.kt` fetches the current picture first and alone, then the next, then the previous. Nothing is fetched ahead on a metered network or while a video plays.
- A server preview is requested first only when the file is 512 KiB or larger.
- Lists fetch thumbnails for 24 rows past the last visible one (`app/.../ui/common/ThumbnailPrefetch.kt`). Thumbnails use a separate HTTP client with 12 requests per host, because OkHttp's default of five made thumbnails queue behind a playing video (`app/.../platform/RemoteThumbnailFetcher.kt`).
- When a storage has no server thumbnails, Wharf shows a file type icon. It never downloads a whole file to make a thumbnail.

### Credentials and trust

- Secrets are a JSON blob encrypted with AES-256-GCM by a key in the Android Keystore. The connection id is bound in as associated data, so a blob copied to another row fails to decrypt (`data/.../crypto/SecretCipher.kt`, `data/.../connections/ConnectionEntities.kt`).
- One trust flow serves TLS and SSH (`core/connection/Trust.kt`). A storage refuses an unknown identity and reports a challenge with host, port, fingerprint and, when it changed, the old fingerprint. The user accepts, a pin is saved for that connection, and the storage is rebuilt.
- With a TLS pin, exactly that certificate is accepted and the host name and issuer are ignored (`storage/copyparty/.../CertificateTrust.kt`). SSH keys are compared by OpenSSH style SHA-256 fingerprint (`storage/sftp/.../HostKeys.kt`). Wharf does not read `known_hosts`.

### Archives on a server

- A zip is listed with two ranged reads: the end of the file, then the central directory (`core/archive/ZipDirectory.kt`).
- RAR and 7z go through a cache of 64 KiB blocks, at most 32 in memory, with one forward stream per reader (`core/archive/SeekableFile.kt`). A 7z has its directory at the end. RAR 5 is walked header by header (`core/archive/NativeArchives.kt`).
- Solid archives are unpacked once into a disk cache with a 1 GiB default limit (`core/archive/UnpackedCache.kt`).
- Over SFTP, Wharf can run the server's own archive tools (`storage/sftp/.../ServerArchives.kt`).

### copyparty features used

From `storage/copyparty/.../CopypartyStorage.kt` and `Up2k.kt`, checked against the [copyparty HTTP API notes](https://github.com/9001/copyparty/blob/hovudstraum/docs/devnotes.md):

| Feature | Request | Notes |
| --- | --- | --- |
| Login | `PW` header | `username:password` when the server uses usernames |
| Listing | `GET ?ls&dots` | JSON with permissions for the folder. There is no stat call: Wharf lists the parent, or sends HEAD |
| Read | `GET` with `Range` | |
| Thumbnails | `GET ?th=w`, `?th=j` | Add `f` for uncropped, `3` for triple size. An SVG reply means no thumbnail |
| Audio transcode | `GET ?th=opus` | |
| Search | `POST ?srch` with `{"q": ...}` | Needs indexing on the server |
| Resumable upload | up2k | Used from 16 MiB. Chunks start at 1 MiB, hash is the first 33 bytes of SHA-512. The server answers with the chunks it still needs |
| Shares | `POST ?share`, `GET ?shares`, `POST ?eshare=rm` | The share list is parsed from HTML |
| Unpost | `GET ?ups` and a delete post | |
| Folder download | `GET ?zip`, `?tar` | |

The API notes also list `?zls` (names inside a zip) and `?zget=path` (one file from a zip). A search of Wharf's copyparty module found neither. FastMedia could use them later to browse a zip with no range reads.

### What to change for FastMedia

- Copy the connection type, capability, trust and known-size ideas closely.
- Drop write-heavy parts at first: up2k, unpost, shares, undo.
- Add a client-side thumbnail path for servers that make none. Desktop users expect thumbnails on SFTP and SMB.
- Read the user's `known_hosts` on desktop.

## OpenDAL or separate crates

### Apache OpenDAL 0.60.0

Released 8 December 2026, Apache-2.0, Rust 1.95 or newer ([crates.io](https://crates.io/crates/opendal)). It is active: the repository had commits on the day of this research. Services are separate crates behind features. The tree at that version has services for SFTP, FTP, WebDAV, S3, Google Drive, OneDrive and Dropbox. There is no SMB service in its feature list, and none for copyparty.

| Service | Good | Gap for FastMedia |
| --- | --- | --- |
| [SFTP](https://github.com/apache/opendal/blob/v0.60.0/core/services/sftp/src/docs.md) | Now built on russh, works on Windows. Password or key | Host key policy is `strict`, `add` or `accept` against `known_hosts`. The documented options have no hook to show a fingerprint and ask. `copy` needs OpenSSH 9.0 or newer |
| [FTP](https://github.com/apache/opendal/blob/v0.60.0/core/services/ftp/src/docs.md) | Built on suppaftp, FTPS supported | No copy or rename. The code loads the OS certificates and its config has no field for a pinned one |
| [WebDAV](https://github.com/apache/opendal/blob/v0.60.0/core/services/webdav/src/docs.md) | Copy and rename. Good notes on server quirks | Basic or bearer login in the backend code, no Digest |
| [S3](https://github.com/apache/opendal/blob/v0.60.0/core/services/s3/src/docs.md) | Read, write, copy, presign, many providers | No rename (S3 has none) |
| [Google Drive](https://github.com/apache/opendal/blob/v0.60.0/core/services/gdrive/src/docs.md) | Paths over Drive ids, refresh tokens, resumable upload | You supply the OAuth sign-in |

A custom HTTP transport can be installed on an operator through `OperationContext` ([docs](https://docs.rs/opendal/0.60.0/opendal/struct.Operator.html)), so certificate pinning is possible for its HTTP services.

OpenDAL has no notion of server thumbnails, live search, share links or a trust prompt. FastMedia needs its own trait for those, so OpenDAL could only sit underneath it. The first three protocols would each hit a gap above. Its strength is the cloud drives, where writing id-to-path mapping by hand is tedious.

Recommendation: do not build on OpenDAL. Use it later for Google Drive, OneDrive and Dropbox if direct support is approved.

[object_store](https://docs.rs/object_store/latest/object_store/) 0.14.3 covers cloud object stores and local files, and its docs explain why it avoids a file system interface. It does not help with file servers.

[remotefs](https://crates.io/crates/remotefs) 1.2.1 offers one trait over FTP, SFTP, SMB and others. It has about 9,000 recent downloads and requires Rust 1.98. I did not study it further.

### Crate per protocol

| Protocol | Pick | Version, date | Licence | Alternatives |
| --- | --- | --- | --- | --- |
| HTTP base | [reqwest](https://crates.io/crates/reqwest) with rustls | 0.13.5, Sep 2026 | MIT or Apache-2.0 | hyper directly |
| copyparty | own client on reqwest | | | none found |
| WebDAV | own client on reqwest plus [quick-xml](https://crates.io/crates/quick-xml) 0.43.0 | | MIT | [reqwest_dav](https://crates.io/crates/reqwest_dav) 0.4.0, Nov 2026 |
| SFTP | [russh](https://crates.io/crates/russh) and [russh-sftp](https://crates.io/crates/russh-sftp) | 0.67.1, Dec 2026 and 4.0.0, Nov 2026 | Apache-2.0 | [ssh2](https://crates.io/crates/ssh2) 0.9.7 (libssh2 binding) |
| SMB | [smb2](https://crates.io/crates/smb2), after a trial against `smb` | 0.45.4, Dec 2026 | MIT or Apache-2.0 | [smb](https://crates.io/crates/smb) 0.13.0, [pavao](https://crates.io/crates/pavao) 0.3.1 |
| S3 | [rusty-s3](https://crates.io/crates/rusty-s3) for signing, reqwest for transport | 0.12.0, Nov 2026 | BSD-2-Clause | aws-sdk-s3 1.167.0, OpenDAL S3 |
| FTP and FTPS | [suppaftp](https://crates.io/crates/suppaftp) with rustls | 13.1.0, Nov 2026 | MIT or Apache-2.0 | none needed |

#### copyparty

The API is plain HTTP with JSON. Listing, ranged reads, thumbnails and search are a small amount of code. Test against version 1.20.29 (4 December 2026, the latest [release](https://github.com/9001/copyparty/releases)) and against an old one.

#### WebDAV

`reqwest_dav` handles Basic and Digest, accepts a caller's own reqwest client, and exposes `start_request`, which lets the caller add a `Range` header ([README](https://github.com/niuhuan/reqwest_dav)). It is maintained and would do. An own client is still a reasonable choice: a viewer needs only PROPFIND, GET, MOVE, COPY, DELETE and MKCOL, and the range, retry and pinning code is shared with copyparty. Start with `reqwest_dav` if time is short.

#### SFTP

russh is pure Rust apart from its crypto backend, async on tokio, and widely used (7.5 million recent downloads). Its [client handler](https://docs.rs/russh/latest/russh/client/trait.Handler.html) has `check_server_key`, which is where the fingerprint prompt fits, and it has a [known_hosts module](https://docs.rs/russh/latest/russh/keys/known_hosts/index.html). The [README](https://github.com/warp-tech/russh) requires exactly one crypto backend, `aws-lc-rs` or `ring`, and describes the `ring` profile as a minimal Ed25519, Curve25519 and ChaCha20 set. Choose `aws-lc-rs` with RSA enabled, since older NAS boxes use RSA keys.

russh-sftp publishes about 203 MiB/s download with 16 concurrent requests and advises `nodelay: true` ([README](https://github.com/AspectUnk/russh-sftp)). Its feature list has no unit tests ticked. Use its positioned reads through a fixed pipeline, as Wharf does with 64 in flight.

ssh2 wraps the C library libssh2. It adds a C build on three systems and has no advantage here.

#### SMB

Three routes:

- OS paths. Windows opens `\\server\share` through normal file calls, and macOS and Linux users can mount a share. Free, and it uses the user's saved login. Listing and reads can block for a long time when the server is asleep, so they must never run on the UI thread.
- `smb2`. Its reader holds one open handle and serves concurrent `read_at(offset, len)` calls ([docs](https://docs.rs/smb2/latest/smb2/client/stream/struct.FileReader.html)), which is exactly what a player and an image loader need. It also has share listing, server side copy, change notification and reconnect ([README](https://github.com/vdavid/smb2/blob/main/crates/smb2/README.md)). Risks: one main author, 32 GitHub stars, version 0.45 with a release on the day of this research, so expect API changes. Its README says it is used in a macOS file manager.
- `smb` from smb-rs. All SMB 2 and 3 dialects, NTLM and Kerberos, optional QUIC, 90 stars ([README](https://github.com/afiffon/smb-rs)). The smb2 README claims it downloads slowly because it sends one read at a time. That is a competitor's claim and I did not verify it.

Rule out pavao. It binds Samba's libsmbclient, points Windows users elsewhere, needs system packages on macOS and Linux, and serializes every SMB call in the process, so one slow read blocks all others ([README](https://github.com/veeso/pavao)).

#### S3

`rusty-s3` signs requests and parses replies and leaves the transport to the caller. That fits a shared reqwest client, and Wharf proved that hand signing is manageable. The package is 62 KB compressed against 1.9 MB for aws-sdk-s3 (crates.io package sizes, which are a hint about compile cost and say nothing exact about binary size). Its [action list](https://docs.rs/rusty-s3/latest/rusty_s3/actions/index.html) has list, get, head, put, delete and multipart, and no CopyObject. Rename needs copy, so that request would have to be signed by hand or left out.

#### FTP and FTPS

suppaftp supports `REST` for offsets, async on tokio, rustls, and implicit TLS behind its `deprecated` feature ([README](https://github.com/veeso/suppaftp)). The maintainer states that rustls supports TLS session reuse and native-tls does not ([issue 93](https://github.com/veeso/suppaftp/issues/93)). With rustls, FastMedia may work with the vsftpd default that Wharf cannot handle. Test that before claiming it.

FTP has no bounded read. Each seek opens a new data connection, so it needs a large forward buffer and a small connection pool.

### Build cost and binary size

- reqwest, russh and suppaftp can all use `aws-lc-rs`. Use one crypto provider across the program so it is compiled and shipped once.
- `aws-lc-rs` needs a C compiler. On x86-64 Windows NASM is recommended but prebuilt objects can replace it. ARM64 Windows needs clang-cl ([requirements](https://aws.github.io/aws-lc-rs/requirements/windows.html)).
- `ring` is the alternative provider. It narrows the SSH algorithm set.
- russh, smb2 and rusty-s3 bring no system libraries, so the same build works on all three systems.
- Put each protocol behind a Cargo feature. This keeps developer builds quick and makes the cost of each one measurable.
- Actual size and compile time per protocol: unverified. Measure in the first build with `cargo bloat` and `cargo build --timings`.

## Cloud drives

| Service | Registration | Barrier | Useful API facts |
| --- | --- | --- | --- |
| Google Drive | Google Cloud project, OAuth client for a desktop app | High | `drive.readonly` and `drive` are restricted scopes. `drive.file` is not, and it only sees files the user opens with or shares to the app |
| OneDrive | Microsoft Entra app registration as a public client, loopback redirect | Medium | `Files.Read` is enough to read. Range requests go to the pre-authenticated download URL, which may expire within minutes. Thumbnails can come with a folder listing |
| Dropbox | Dropbox app with chosen scopes | Low to medium | Development apps may link up to 500 users |

Google Drive details:

- Google lists the application types allowed to use restricted scopes: backup and sync, productivity and education, reporting and security ([scope guide](https://developers.google.com/workspace/drive/api/guides/api-specific-auth)). A media viewer would have to argue its case.
- An app that accesses restricted data from or through a server needs a security assessment, repeated at least every 12 months ([restricted scope page](https://developers.google.com/identity/protocols/oauth2/production-readiness/restricted-scope-verification)). The page does not say outright that a client-only desktop app is exempt. A [developer forum question](https://discuss.google.dev/t/does-a-client-only-android-app-with-no-server-need-the-casa-security-assessment-for-drive-readonly/393638) on that point had no official answer. Treat this as unresolved.
- Apps with fewer than 100 users can skip verification and show a warning screen ([help page](https://support.google.com/cloud/answer/13464323)).
- rclone says its shared Google client id is being retired and will stop working during 2026, and that users must make their own ([rclone Drive page](https://rclone.org/drive/)). An established open source project gave up on a shared id, which is a strong warning. In testing mode grants expire after a week.

OneDrive details:

- The port of a `localhost` redirect is ignored when matching, so an app can listen on any free port ([redirect rules](https://learn.microsoft.com/en-us/entra/identity-platform/reply-url)).
- Where risk-based consent is on, users in other organisations cannot consent to most unverified multitenant apps. Publisher verification needs a verified partner account for an organisation ([overview](https://learn.microsoft.com/en-us/entra/identity-platform/publisher-verification-overview)). That page describes the limit for tenants. I read this as leaving personal accounts usable without it, which is unverified.
- Range and URL rules: [download content](https://learn.microsoft.com/en-us/graph/api/driveitem-get-content?view=graph-rest-1.0). Thumbnails up to 800 px and custom sizes, with `$expand=thumbnails` on a listing: [thumbnails](https://learn.microsoft.com/en-us/graph/api/driveitem-list-thumbnails?view=graph-rest-1.0). The same page says the expansion does not work on OneDrive for Business and SharePoint.

Dropbox details: after 50 linked users the project has two weeks to apply for and get production status, or linking new users stops ([developer guide](https://docs.dropboxapi.com/dropbox-api/docs/developer-resources/developer-guide)). Range support on file download and the thumbnail endpoint were not checked.

A desktop client cannot keep a secret in an open source binary. Use the authorization code flow with PKCE, the system browser and a loopback redirect. [oauth2](https://crates.io/crates/oauth2) 5.0.0 is the usual crate, last released January 2025.

### rclone

Two ways to use it:

- The user runs `rclone mount` and opens the folder. This needs no code in FastMedia and works for every rclone remote.
- FastMedia finds the user's `rclone` and starts it in remote control mode. The [rc API](https://rclone.org/rc/) has `operations/list` for JSON listings, and `--rc-serve` gives file content over HTTP with Range support. The default bind is `localhost:5572`. FastMedia should set its own random port, user and password.

This gives Drive, OneDrive, Dropbox and many others with no OAuth app of our own. The costs: a second process, no server thumbnails, another configuration format, and the Google client id problem moves to the user. The [librclone](https://crates.io/crates/librclone) binding (0.9.0, February 2025, under 4,000 recent downloads) would pull a Go build into every release. Avoid it.

Recommendation: "Use my rclone remotes" as an optional place type after the six protocols. Do not bundle rclone. Then consider direct OneDrive support first among the drives, since its thumbnails suit a viewer and its registration is lighter than Google's.

## Virtual file system trait

The basic unit should be an opened file that can read at an offset. HTTP ranges, SFTP reads and the smb2 reader all have that shape. FTP emulates it with one forward stream.

```rust
pub struct Location { pub place: PlaceId, pub path: RemotePath }

pub struct Entry {
    pub loc: Location,
    pub kind: EntryKind,          // File, Folder, Link
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    pub etag: Option<String>,     // when the listing gives one
}

bitflags! {
    pub struct Caps: u32 {
        const RANGE_READ       = 1 << 0;
        const WRITE            = 1 << 1;
        const RENAME           = 1 << 2;
        const DELETE           = 1 << 3;
        const SERVER_COPY      = 1 << 4;
        const SEARCH           = 1 << 5;
        const THUMBNAILS       = 1 << 6;
        const TREE_LIST        = 1 << 7;
        const WATCH            = 1 << 8;
        const RESUMABLE_UPLOAD = 1 << 9;
        const SHARE_LINKS      = 1 << 10;
        const ARCHIVE_MEMBERS  = 1 << 11;
    }
}

#[async_trait]
pub trait Storage: Send + Sync {
    fn caps(&self) -> Caps;                 // what the protocol and server can do
    async fn list(&self, dir: &RemotePath) -> Result<Listing>;   // entries + folder rights
    async fn stat(&self, path: &RemotePath) -> Result<Entry>;
    async fn open(&self, path: &RemotePath, known: Option<&Entry>) -> Result<Box<dyn RemoteFile>>;

    async fn write(&self, path: &RemotePath, src: Body, opts: WriteOpts) -> Result<Entry> { unsupported() }
    async fn rename(&self, from: &RemotePath, to: &RemotePath, replace: bool) -> Result<()> { unsupported() }
    async fn delete(&self, path: &RemotePath, recursive: bool) -> Result<()> { unsupported() }
    async fn mkdir(&self, path: &RemotePath) -> Result<()> { unsupported() }
    async fn copy(&self, from: &RemotePath, to: &RemotePath) -> Result<()> { unsupported() }

    fn thumbnails(&self) -> Option<&dyn Thumbnails> { None }
    fn search(&self) -> Option<&dyn Search> { None }
}

#[async_trait]
pub trait RemoteFile: Send + Sync {
    fn size(&self) -> Option<u64>;
    fn version(&self) -> Version;           // size, mtime, etag at open
    fn reopen_cost(&self) -> u64;           // bytes worth skipping before a new request
    async fn read_at(&self, offset: u64, len: usize, cancel: &CancellationToken) -> Result<Bytes>;
}
```

Notes on the design:

- Local folders implement the same trait, but the image path should ask for a real file path first and open it directly. Local speed must not pay for the abstraction.
- `open` takes the known entry. This prevents the listing-per-seek fault Wharf had.
- `caps` states what a server can do. What the account may do varies per folder, so rights belong in `Listing`.
- Listings should arrive in pages or as a stream. S3 and the cloud drives page, and a folder of 50,000 files should show its first rows early.
- `rename` must report "crosses volumes" and "no single-step replace". S3 rename is copy then delete, and the UI should say so for a folder.
- Errors are one enum with the cases Wharf uses, including `TrustNeeded(Challenge)` for certificates and host keys.
- Every call takes or honours cancellation. Fast next and previous produces many abandoned requests.
- Write one contract test suite and run it against every protocol, as Wharf does in `core/src/testFixtures/.../StorageContractTest.kt`.

## Streaming video and audio

### libmpv stream callbacks

mpv lets a program register a protocol such as `fastmedia://` with open, read, seek, size, close and cancel callbacks ([stream_cb.h](https://github.com/mpv-player/mpv/blob/master/include/mpv/stream_cb.h)). Rules from that header:

- Reads block until data arrives. Short reads are allowed.
- mpv seeks to 0 straight after opening to test whether the stream can seek.
- The callbacks must not call the same mpv instance, or they deadlock.
- Cancel arrives from another thread and must not block. It interrupts a read stuck on a dead server.
- The header says the API is not stable yet.

The Rust wrapper [libmpv2](https://crates.io/crates/libmpv2) 7.0.1 (November 2026, LGPL-2.1) has a `Protocol` type. Its [source](https://github.com/kohsine/libmpv-rs/blob/HEAD/src/mpv/protocol.rs) covers open, close, read, seek and size. It has no cancel callback. Register the protocol through the raw bindings so cancel works, or contribute it to the wrapper.

### FFmpeg directly

With FFmpeg the same job is a custom `AVIOContext` with read and seek callbacks and an interrupt callback. It fits if the video study chooses FFmpeg. FFmpeg gives no ready packet cache, so FastMedia would write the read ahead logic itself.

### Loopback HTTP server

Works with any player that takes a URL, and Wharf has proved it. The drawbacks on desktop: another thread pool, HTTP parsing on both ends, and a port that other local programs and users can reach. It needs a random token in the path, a bind to 127.0.0.1 only, and an answer of 404 without the token. Some security software also inspects local ports (unverified).

Recommendation: stream callbacks for libmpv. Design the reader underneath as a plain `Read + Seek + cancel` object, so a loopback server or an FFmpeg adapter can use it unchanged.

### Read ahead and buffers

- Bounded ranges that grow: 64 KiB for the header, then 512 KiB doubling to 4 MiB. Allow 8 or 16 MiB on fast links after testing.
- Keep the first 2 MiB and the last 1 MiB of an open file in memory. Containers are often parsed by reading the head, then the index at the end, then the head again.
- Forward seeks shorter than the reopen cost are read through. Start from Wharf's numbers.
- SFTP: 64 requests in flight. SMB: 4 to 8 reads of the negotiated size. FTP: one stream and a big buffer.
- mpv options to set: `cache=yes`, `demuxer-max-bytes` 150 MiB, `demuxer-max-back-bytes` 50 MiB, `stream-buffer-size` 4 MiB for MP4 files that seek a lot. The [mpv manual](https://github.com/mpv-player/mpv/blob/master/DOCS/man/options.rst) gives a default stream buffer of 128 KB and names MP4 and uncached network streams as cases for a larger one. Set the cache explicitly, since mpv may not treat a custom protocol as a network source.
- 150 MiB per player is a lot on a laptop with 8 GB of RAM. Lower it to 64 MiB when memory is short.
- Pause image prefetch while a video is playing.
- Remember the server and file version at open. If either changes in mid-play, stop with a clear message.

Music uses the same reader. Open the next track about 10 seconds early for gapless play.

## Fast image browsing over a network

What to show, in order:

1. The decoded picture from memory.
2. The original from the disk cache.
3. A preview: cached thumbnail, then server thumbnail, then embedded thumbnail.
4. The original from the network, swapped in when decoded.

### Server thumbnails

copyparty: `?th=wf3` gives an uncropped WebP at triple size. The default thumbnail size is 320x256 (`--th-size` in [the server options](https://github.com/9001/copyparty/blob/hovudstraum/copyparty/__main__.py)), so the triple size is about 960x768, enough for a first full window view. Use `?th=w` for the grid. The server falls back to JPEG without WebP support, and an admin can force crop or size, so read the real dimensions from the reply. An SVG reply means there is none.

Nextcloud has a preview endpoint and OneDrive returns thumbnails with a listing. Both fit the same `Thumbnails` trait.

### Embedded thumbnails

For SFTP, SMB, WebDAV, S3 and FTP:

- JPEG: read the first 128 KiB. A JPEG segment length is a 16-bit field, so the EXIF block and its thumbnail fit in the first 64 KiB or so. The thumbnail is usually about 160x120, good for a small grid cell only. The same bytes give size and orientation.
- RAW files: read the TIFF directories first, then the byte range of the embedded JPEG preview. Two or three requests, and the preview is often large.
- HEIC: read the header boxes, then the range of the thumbnail item.
- Files under about 512 KiB: fetch the whole file.
- No embedded thumbnail: download the original only for visible cells, only below a size limit, and only on an unmetered link.
- Video: use the server's thumbnail or an icon. Decoding a frame over the network costs several megabytes per file, so make it a setting.

Parsers: [kamadak-exif](https://crates.io/crates/kamadak-exif) 0.6.2 (November 2026, BSD-2-Clause) and [nom-exif](https://crates.io/crates/nom-exif) 3.8.2 (December 2026), which reads HEIC, CR3 and RAF and accepts bytes in memory. Whether nom-exif returns the thumbnail bytes for each format is unverified.

### Prefetch

- Current picture first, with nothing else competing. Then next, then previous. Then one more in the direction of travel.
- While the user holds the arrow key, fetch thumbnails only. Start the original when they stop for about 80 ms (a starting value to tune).
- Share a download between the prefetcher and the viewer, and give an abandoned one a 300 ms grace period.
- One queue per server with priorities: current file, playing video, next file, previous file, visible thumbnails, thumbnails ahead.
- Skip prefetch above a size limit, on metered networks and for paid S3 egress if the user says so.
- Prefetch 24 rows of thumbnails past the edge of the grid. Drop requests for rows that scrolled away.

### Disk cache

- Key: BLAKE3 of place id, path, size, and ETag or modification time, plus the thumbnail size. An edited file then gets a new key and the old entry ages out. This identifies a version of a file. A key made from file content would need the whole download first.
- No size or no date and no ETag: do not cache on disk.
- Two folders with separate limits: thumbnails 512 MB, originals 2 GB, both changeable. One original may use at most an eighth of the limit. These desktop limits are proposals.
- Write to a temporary name, then rename. Keep the index (key, size, last use) in the app's SQLite database and evict the least recently used.
- Plain files let the image decoder map or open them directly. [cacache](https://crates.io/crates/cacache) 13.1.0 adds integrity checks this use does not need. [foyer](https://crates.io/crates/foyer) 0.22.6 is a hybrid memory and disk cache aimed at services. A few hundred lines of own code should be enough.
- Private photos will sit in this folder. Use owner-only permissions, offer "do not cache this place", and clear a place's files when it is removed.

### Connections and HTTP/2

- reqwest keeps idle connections without a limit per host by default and does not cap parallel requests ([ClientBuilder](https://docs.rs/reqwest/latest/reqwest/struct.ClientBuilder.html) documents the idle pool). Add a semaphore: about 12 thumbnails, 2 originals, 2 video ranges per server.
- copyparty's README says it does not speak HTTP/2 and that HTTP/1.1 can be faster ([README](https://github.com/9001/copyparty)). Tune for HTTP/1.1 keep-alive and let HTTP/2 happen by negotiation behind a reverse proxy.
- On HTTP/1.1 a dropped response closes the connection. Bounded ranges avoid that. On HTTP/2 a cancelled request ends only its own stream.
- One SSH or SMB session per server carries many requests at once. A second session for video keeps thumbnails from delaying it.
- Cache folder listings for the session and show the old one while refreshing.

## Credentials, certificates and host keys

### Storing secrets

[keyring](https://crates.io/crates/keyring) 4.2.0 is the current stable version. 5.0.0-alpha.2 came out on the day of this research and changes how a store is chosen, so pin version 4 and review 5 when it is final. Stores are separate crates: Windows Credential Manager, macOS Keychain, and Secret Service on Linux through zbus or libdbus ([guide](https://github.com/open-source-cooperative/keyring-rs/wiki/Keyring-Crate)).

- A Windows credential holds at most 2560 bytes ([CREDENTIALW](https://learn.microsoft.com/en-us/windows/win32/api/wincred/ns-wincred-credentialw)). An RSA 4096 private key or a set of OAuth tokens can exceed that.
- So copy Wharf's layout: keep one random 32-byte key in the OS store, and store each connection's secrets encrypted in SQLite with an AEAD cipher, with the connection id as associated data. This also means one keychain prompt on macOS in place of one per server.
- The Windows store defaults to `Enterprise` persistence, which can roam with a domain profile. Ask for `Local` ([store docs](https://docs.rs/windows-native-keyring-store/latest/windows_native_keyring_store/)).
- Linux without a Secret Service (minimal window managers, some containers) needs a fallback: ask for the password each session, or an encrypted file with a passphrase. Never write plain text without asking.
- For SSH keys, store the path to the key file and try the agent first.
- An unsigned macOS build may prompt for keychain access after each update, since access is tied to the signature (unverified, test it).

### TLS

- Use rustls with [rustls-platform-verifier](https://crates.io/crates/rustls-platform-verifier) 0.7.1, which asks the OS. Company and home certificate authorities installed by the user then work.
- For pins, implement rustls's [ServerCertVerifier](https://docs.rs/rustls/0.23.49/rustls/client/danger/trait.ServerCertVerifier.html). With no pin, call the platform verifier and turn a failure into a challenge with the SHA-256 fingerprint and subject. With a pin, compare the leaf certificate's hash. Still verify the handshake signatures in both cases. Skipping them would let anyone replay a public certificate.
- Pass the config to reqwest through `tls_backend_preconfigured`. Its docs warn that the method has no semver guarantee, so pin reqwest and rustls together. rustls 0.24 is in development.
- The same config serves WebDAV, S3, copyparty and FTPS.
- Pins belong to one connection, host and port. A changed certificate shows the old and new fingerprint and a stronger warning.
- Warn before sending a password over plain HTTP or FTP to an address outside the local network.

### SSH host keys

- Look in FastMedia's own pins, then in `~/.ssh/known_hosts` for reading only. A match there skips the prompt.
- Unknown key: show type and SHA-256 fingerprint in OpenSSH form and ask. Changed key: block, show both, and require a separate confirmation.
- Save new keys in FastMedia's database. Writing to the user's `known_hosts` should be an option.
- `~/.ssh/config` aliases and jump hosts are common among desktop users. Leave them for a later version and say so in the docs.

## Archives on a server

Opening zip and CBZ over ranges is cheap with `RemoteFile::read_at`: the end of the file, the directory, then one member. [rc-zip](https://crates.io/crates/rc-zip) 5.4.1 does no I/O itself, so it can sit on any reader. [async_zip](https://crates.io/crates/async_zip) 0.0.19 is async. RAR and 7z need a block cache and a solid archive needs a full pass. Put zip and CBZ in a second release and the others later.

## Transfers

A viewer needs less than Wharf, which is a file manager. Wharf's queue engine and runner are about 1,340 lines (`QueuedTransferEngine.kt`, `TransferRunner.kt`) before the journal, stores and UI.

First version:

- Save a copy to a local folder, with progress and cancel. Write to a `.part` file and rename at the end.
- Resume that download when size and date or ETag still match.
- Rename and delete on the server, behind a confirmation, if culling photos is in the feature list. Remote delete usually has no trash, and the dialog must say so.

Later:

- A queue in SQLite with pause, retry and restart after a crash.
- Upload, first plain, then up2k and S3 multipart.
- Copy between two places, streamed through the computer.

Design `write` in the trait now and leave most implementations returning unsupported.

## Order of work

| Step | What | Why here |
| --- | --- | --- |
| 0 | OS mounts and UNC paths | Gives SMB, NFS and rclone mounts for free. Forces all file calls off the UI thread |
| 1 | copyparty | The owner's server. Tests thumbnails, search and ranges. Builds the HTTP, TLS pin and cache layers used by WebDAV and S3 |
| 2 | SFTP | Reaches any machine with SSH. Its session, host key and pipelining differ from HTTP, so it shows early whether the trait is right |
| 3 | WebDAV | Small once step 1 exists. Reaches Nextcloud, ownCloud and many NAS boxes |
| 4 | SMB, in-app | Best for home NAS users. Waits because step 0 covers basic use and the crates are young |
| 5 | S3 compatible | Shares the HTTP layer. Fewer people browse photos there |
| 6 | FTP and FTPS | Slowest to seek and falling out of use. Still needed to match Wharf |
| 7 | rclone remotes | All cloud drives with no OAuth app |
| 8 | Nextcloud extras, OneDrive, then Dropbox and Google Drive | Each needs sign-in work and a registration. Google last |

Why SFTP is second and WebDAV third: WebDAV is cheaper, and for the owner it adds little, since the native copyparty client already covers the same server. Two HTTP protocols in a row would also let HTTP assumptions leak into the trait. If early users are mostly on Nextcloud, swap steps 2 and 3.

If NAS users turn out to be the main audience, move SMB to step 3.

## Decisions needed

1. Are copyparty and SFTP the right first two, or should WebDAV or SMB replace SFTP?
2. Are remote places read only in the first version, or are rename and delete included?
3. Which video backend? The stream callback design depends on libmpv. FFmpeg would need its own packet cache.
4. Is a dependency on `smb2` acceptable, given one main author and frequent releases?
5. Should rclone be the only route to cloud drives, or will the project register and maintain its own OAuth apps?
6. Default cache limits, and whether a new place caches private files on disk by default.
7. Should FastMedia import Wharf connections? Wharf's keys never leave the phone's Keystore, so an export feature would have to be added there.

## Not verified

- Compile time and binary size of any crate.
- Real throughput of russh-sftp, smb2 and smb against a home NAS.
- FTPS session reuse against vsftpd with suppaftp and rustls.
- Guest login with smb2.
- Google's position on client-only apps and the security assessment.
- Consent for personal Microsoft accounts with an unverified publisher.
- Dropbox range requests and thumbnails.
- Embedded thumbnail extraction per format in nom-exif.
- mpv's automatic cache choice for a custom protocol.
