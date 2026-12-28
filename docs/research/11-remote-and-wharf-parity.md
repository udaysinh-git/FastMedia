# 11: Remote places and parity with Wharf

A build list. It comes from reading the FastMedia and Wharf sources, the copyparty server source and the documentation and forums of comparable apps. Nothing was run, so every defect in section 1 marked "from code" needs a failing test before it is fixed. The earlier study in [03-remote-storage.md](03-remote-storage.md) covers the crates in more depth.

Sizes: S is about an hour for a developer agent, M a session, L several sessions. Priorities: now, soon, later, skip.

## 1. State of remote support today

### Works, and tested against real servers on the Linux runner only

- copyparty over HTTP: login, listing, ranged reads, server thumbnails (`?th=wf3`) for pictures over 512 KiB, films through mpv's stream callbacks.
- SFTP: key file, password, keyboard interactive login, `known_hosts`, host key question, ranged reads.
- Add, edit, test, sign in, disconnect and remove a connection. Passwords go to the key store of the system.
- Original files are kept on disk up to 5 GiB, thumbnails persist, failed reads are retried after 0.5, 1 and 2 s.

### Stubbed or absent

- `Storage` in `crates/fm-vfs/src/storage.rs` is read only. `commands/files.rs`, `commands/edit.rs` and `crates/fm-db/src/lib.rs` are empty. There is no download, upload, copy, rename or delete.
- Two protocols. No WebDAV, SMB, S3 or FTP.
- `settings.toml` has no remote settings.
- Reconnecting by itself, listings kept for offline use, cache marks, "Keep offline", "Clear cache" and the transfers panel are in `docs/design/ui-spec.md` and unbuilt (bugs 277, 278).
- Films and songs on servers have no thumbnails, EXIF is read for local files only (bug 256), and 3D models on servers do not open (bug 236) although `is_remote_file` accepts them.
- `places.go` is bound to Ctrl+G and does not exist (bug 281).

### Untested

- Any remote access on Windows and macOS. `crates/fm-net/tests/servers.rs` skips itself there.
- The key stores of the three systems, used from the dialog (bugs 227, 282).
- HTTPS copyparty, a reverse proxy, and an account that may read only some folders.
- Seeking on a slow server, and closing a film during a stall (bug 283).

### Defects that stop a first connection

"i cannot connect to remote services like copyparty and stuff" has at least six candidate causes.

| Defect | Where | Evidence | What the user sees |
| --- | --- | --- | --- |
| A host typed as `nas.local:3923` is accepted, then treated as IPv6 and written `[nas.local:3923]` | `places/form.rs` `connection()`, `connections.rs` `id()` | from code | Connection lost, with a correct address on screen |
| copyparty answers HTTPS with a self signed certificate by default, and FastMedia has no way to approve one | `fm-net/src/copyparty.rs` | bug 218 | Ticking "Use HTTPS" always fails at home |
| From 1.20 copyparty lists the readable volumes at the root for an account that cannot read the root itself, with `"perms": []`. FastMedia throws the listing away when `perms` is empty | `copyparty.rs` line 184, server function `tx_ls_vols` | from code, both sides | "Permission denied" or a login that never ends, unless a folder was typed |
| A redirect from HTTP to HTTPS becomes `IsAFolder` | `copyparty.rs` `send()` | from code | An error about a folder |
| Pasting `http://user:password@host/` is refused without a reason | `form.rs` `take_address` | from code | "This is no name of a server." |
| After nine wrong passwords in an hour copyparty bans the address for a day, and the server's text is not shown | `copyparty.rs` | from code | The right password looks wrong |

One more loses data that the user typed: changing host, port, user or HTTPS in the edit dialog changes `Connection::id()`, so the saved password is removed and none is stored under the new id (from code, `fm-engine/src/remotes.rs` `save()`).

## 2. Parity with Wharf

"Desktop" says whether the feature belongs in FastMedia.

### Connections and trust

| Wharf capability | FastMedia | Desktop | Priority | Size |
| --- | --- | --- | --- | --- |
| copyparty browsing and streaming | partly: the defects above | yes | now | M |
| SFTP browsing and streaming | partly: no agent, no `~/.ssh/config`, no idle disconnect | yes | soon | M |
| WebDAV with Basic and Digest login | no | yes | now | M |
| SMB 2 and 3, with a list of shares to pick from | no (an OS mount or UNC path works as a local folder) | yes | soon | L |
| S3: R2, Amazon, Backblaze B2, Wasabi, MinIO, custom | no | yes | soon | L |
| FTP, FTPS explicit and implicit | no | yes | soon | M |
| Servers found on the network (`_http`, `_webdav`, `_sftp-ssh`, `_smb`, `_ftp`) | no | yes | soon | M |
| One trust question for certificates and host keys, a pin per connection, a warning when it changes | partly: SSH only | yes | now | M |
| Trusted servers page to remove a pin | no | yes | soon | S |
| Form built from a field list per protocol | no: written by hand for two | yes | now | M |
| Key text pasted or imported from a file | partly: path typed by hand | yes, with a file picker | now | S |
| Lookup button for shares and buckets | no | yes | soon, with SMB and S3 | S |
| Precise login errors (wrong key, wrong region, clock skew, bucket missing) | no | yes | soon, with S3 | S |
| Secrets encrypted with a device key | yes: key store of the system | yes | done | |
| State per place, quiet probe, 60 s freshness | partly: state only after an action, no retry by itself | yes | now | M |
| App lock | no | no, the OS session lock does it | skip | |

### Browsing and caching

| Wharf capability | FastMedia | Desktop | Priority | Size |
| --- | --- | --- | --- | --- |
| Listing shown at once from memory, then refreshed | no | yes, and on disk | now | M |
| Thumbnails 24 rows ahead of the scroll | partly: visible cells | yes | soon | S |
| Server preview first, original after | yes | yes | done | |
| Next and previous picture fetched ahead, paused while a film plays | partly: 2 ahead and 1 behind, no pause, no limit per kind of work | yes | soon | M |
| Search across every server, streamed and ranked | no | yes | soon | M |
| copyparty search (`?srch`) used when there is an index | no | yes | soon | S |
| Gallery wall of a folder and all its subfolders, grouped by month or folder | no | yes | soon | L |
| Cache page: size and clear per kind | no | yes | now | M |
| Starred items | no | yes, as pinned folders | soon | S |
| Folder size and details | no | yes | soon | S |
| Storage analyser: blocks, rings, biggest files, duplicates | no | yes, but outside a viewer's core | later | L |
| Network limits on metered connections | no | yes, one switch | later | S |

### Files and transfers

| Wharf capability | FastMedia | Desktop | Priority | Size |
| --- | --- | --- | --- | --- |
| Save a copy to the computer | no | yes | now | M |
| Rename, new folder, delete on a server | no | yes | now | M |
| Upload, with a temporary name until complete | no | yes, including drag from the file manager | now | M |
| Copy and move between any two places | no | yes | soon | M |
| Queue with pause, resume, cancel, retry that survives a restart | no | yes | now | L |
| Conflicts: skip, replace, keep both, apply to all | no | yes | now, with the queue | S |
| Copy on the server where it can (copyparty `?copy=`, WebDAV COPY, S3) | no | yes | soon | S |
| Resumable upload (copyparty up2k, S3 multipart) | no | yes | soon | M |
| Transfer on Wi-Fi only | no | no | skip | |
| Finished notification | no | yes | soon | S |

### copyparty extras

| Wharf capability | FastMedia | Desktop | Priority | Size |
| --- | --- | --- | --- | --- |
| Create a share link with expiry, password and upload right | no | yes | soon | M |
| List and revoke share links | no | yes | soon | S |
| Recent uploads with undo (`?ru&j`, `?delete`) | no | yes | later | S |
| Folder as zip or tar | no | yes, as "Save folder as zip" | soon | S |
| Opus stream for slow links (`?th=opus`) | no | yes, as a setting | later | S |
| Unzip through a server hook | no | no, it needs server setup | skip | |

### Playback

| Wharf capability | FastMedia | Desktop | Priority | Size |
| --- | --- | --- | --- | --- |
| 150 MiB read ahead, 50 MiB kept behind, choices to 500 MB | partly: `cache=yes` with mpv's defaults | yes | now | S |
| First 2 MiB of a film kept, reopen cost per protocol | no | yes | soon | S |
| Loaded part drawn on the timeline | no: `cached` is always empty (bug 243) | yes | now | S |
| Film goes on after a dropped network | no: about 3 retries, then it ends | yes | now | M |
| Subtitle files next to a remote film | no lookup found in the code | yes | now | S |
| Position kept across restarts | no: this session only | yes | now | M |
| Continue list of started films | no | yes | soon | S |
| Next episode with countdown, shows by file name, skip intro | no | yes | later | L |
| Second subtitle track, screenshots, chapters | partly: chapters | yes | soon | S |
| A to B loop, speed, track delays | yes | yes | done | |
| Seek previews | no for servers | yes, from the block cache only | later | M |
| Bookmarks in a film | no | yes | later | S |
| Crop for IMAX aspect changes | no | no | skip | |
| Music queue, gapless, lyrics, ReplayGain, equalizer | no | yes, queue and lyrics first | later | L |
| Sleep timer | no | no | skip | |
| Headset mode | no | no; 360 viewing has its own plan in [04](04-3d-immersive-hdr.md) | skip | |

### Documents, archives and system

| Wharf capability | FastMedia | Desktop | Priority | Size |
| --- | --- | --- | --- | --- |
| Open zip and tar as folders, on servers by ranged reads | no | yes | soon | L |
| RAR and 7z as folders | no | yes | later | L |
| Extract and pack through the queue | no | yes, extract first | later | M |
| Extract on the server over SSH | no | no, too rare | skip | |
| Comics: CBZ, CBR, folders; double page, webtoon, right to left, progress | no | yes | later | L |
| PDF on servers | no: `is_remote_file` leaves documents out | yes, when local PDF is there | soon | S |
| EPUB reader | no | later, if documents become a goal | later | L |
| Text files | no | yes, read only | later | S |
| Open with another app | no for server files | yes, through a cached copy | soon | S |
| Receive a share, Android document provider, share sheet | no | no; drag, paste and "Open with" replace them | skip | |

Wharf plans vaults, two way sync, casting, subtitle search, audiobooks and a phone server without having built them. For FastMedia: subtitle search later, the others skip.

## 3. Missing features found by using it as a NAS owner

These are in addition to the parity rows. Paths are under `crates/`.

### First connection

| Feature | What the user sees | Files | Priority | Size |
| --- | --- | --- | --- | --- |
| Any pasted address fills the form | `http://192.0.2.5:3923/photos` or `nas:3923` in Host sets type, host, port, HTTPS and folder. A password in the address moves to the password field | `fm-shell/src/places/form.rs`, `fm-config/src/connections.rs` | now | S |
| Type found by asking | "Detect" sends one request and picks copyparty or WebDAV, and tries HTTPS when HTTP redirects | `fm-net/src/probe.rs` (new), `places/form.rs` | now | S |
| Errors that name the cause | Separate texts for name not found, refused, timed out, HTTPS needed, certificate not trusted, wrong login, account may not read this folder, banned for a time | `fm-core/src/error.rs`, `fm-net/src/copyparty.rs`, `places/mod.rs` `explain()` | now | M |
| Certificate approval | Fingerprint, issuer and expiry, with "Trust once", "Trust and remember", "Cancel" | `fm-net/src/tls.rs` (new), `access.rs`, `places/dialog.rs` | now | M |
| Accounts limited to some folders | The root shows the folders that the account may read | `fm-net/src/copyparty.rs` | now | S |
| Folder picker after a test | "Start folder" can be browsed after Test connection succeeds | `places/dialog.rs`, `places/form.rs` | soon | S |
| Password kept on edit | Changing the port does not ask for the password again | `fm-engine/src/remotes.rs`, `fm-config/src/connections.rs` | now | S |

Cyberduck users report the opposite of this: "Always trust" that does not stick ([11425](https://lists.cyberduck.io/pipermail/cyberduck-trac/2020-December/044831.html)) and self signed servers that fail without an error ([11635](https://lists.cyberduck.io/pipermail/cyberduck-trac/2021-March/045618.html)). VLC users report being asked again for a saved login ([SFTP](https://forum.videolan.org/viewtopic.php?p=443900), [every subfolder](https://forum.videolan.org/viewtopic.php?p=531719); both read as search excerpts only). A test should prove that one approval and one login last across a restart.

### Daily use

| Feature | What the user sees | Files | Priority | Size |
| --- | --- | --- | --- | --- |
| Reconnects by itself | "nas: offline, retrying in 20 s" with Retry. After sleep or a network change the folder comes back without a click | `fm-shell/src/places/mod.rs`, status bar, `fm-vfs/src/remote.rs` | now | M |
| Last known listing | A visited folder opens at once with "Checked 2 h ago", also offline | `fm-vfs/src/listings.rs` (new), `fm-shell/src/browser/` | now | M |
| Listing shown while it loads | First rows of a large folder before the last ones arrive, for SFTP, WebDAV and S3 | `fm-vfs/src/remote.rs`, `fm-net/src/sftp.rs` | soon | M |
| Mark for cached files | A tick on files that open without the server | `fm-vfs/src/remote/originals.rs`, `browser/` | soon | S |
| Keep offline | Right click a folder, progress in transfers, a pin icon afterwards. Never removed by the size limit | `originals.rs`, `fm-engine/src/transfers/` | soon | M |
| Thumbnails without a server thumbnailer | SFTP, WebDAV and SMB pictures show the embedded EXIF preview through one ranged read. Files under 8 MB are read whole | `fm-engine/src/thumbs/job.rs` | now | M |
| Film and song thumbnails | copyparty makes them (`?th`). Elsewhere a frame is taken only when the setting allows it | `fm-engine/src/thumbs/mod.rs`, `media_thumbs.rs` | now | S |
| EXIF and 3D models on servers | The info panel is filled, models open | `fm-shell/src/info.rs`, `fm-shell/src/viewer/model.rs` | soon | S |
| Go to an address | Ctrl+G accepts `nas/photos/2024`, a saved name or any pasted address. An unknown server offers to be added | `fm-shell/src/commands/places.rs` | soon | S |
| Order, pin and tree in the sidebar | Drag to reorder, pin a deep folder, arrow keys (bug 276) | `fm-shell/src/sidebar.rs`, `connections.rs` | soon | M |
| Idle connections closed | Nothing to see. The server is not held awake | `fm-net/src/sftp.rs`, `net.rs` | soon | S |

XnView MP froze on an SMB share because its tree looked for subfolders in every folder ([thread](https://newsgroup.xnview.com/viewtopic.php?p=213281)), so a folder tree here must list only what the user opens. One Infuse user counted old WebDAV streams left open after each seek ([thread](https://community.firecore.com/t/infuse-does-not-close-outstanding-webdav-https-connections-when-seeking-causes-slow-streaming-speed/28898.md)). The film test should count open requests after twenty seeks.

### Moving files

| Feature | What the user sees | Files | Priority | Size |
| --- | --- | --- | --- | --- |
| Save a copy | Ctrl+S or the menu, one file or a selection, progress in the status bar, resumes after a drop | `fm-engine/src/transfers/` (new), `fm-shell/src/commands/files.rs` | now | M |
| Copy and paste through the clipboard | Ctrl+C on server files, paste into the file manager. The files are fetched first, with progress | `commands/files.rs`, `fm-platform/` | soon | M |
| Drag out to the desktop | Same, by drag. Windows needs delayed rendering | `fm-platform/` | later | L |
| Drop files on a server folder | Upload starts, conflicts are asked once | `transfers/`, `browser/` | now | S |
| Delete with an honest question | "Delete 3 files from nas? They cannot be restored." No recycle bin is promised | `commands/files.rs` | now | S |
| Copy address | Copies the server address without the password | `commands/places.rs` | soon | S |

Cyberduck keeps its transfer list across a restart and offers resume, rename, skip and overwrite ([docs](https://docs.cyberduck.io/cyberduck/transfer/)). WinSCP writes to a temporary name, renames at the end and reconnects during a transfer ([docs](https://winscp.net/eng/docs/ui_pref_resume)). The queue should do both.

### Trust

| Feature | What the user sees | Files | Priority | Size |
| --- | --- | --- | --- | --- |
| Read only switch per place | Delete, rename and upload are hidden for this place | `connections.rs`, `commands/files.rs` | soon | S |
| Do not cache this place | Nothing from it is written to disk | `originals.rs`, thumb store, `connections.rs` | soon | S |
| Remove asks about the cache | "Also delete 1.2 GB kept from this place", ticked | `places/dialog.rs`, `originals.rs` | now | S |
| Plain HTTP notice outside the home network | A warning before a password goes out unencrypted to a public address | `places/dialog.rs` | soon | S |
| Statement about saved passwords | The dialog says which key store is used, or that the password lasts for this session | `places/dialog.rs` | soon | S |

Mountain Duck sets the cache limit per bookmark, keeps offline files out of the clean-up and removes the cache with the bookmark ([docs](https://docs.cyberduck.io/mountainduck/connect/sync/)).

## 4. Protocols still to build, in order

Before the first one, three changes save work in all of them:

1. Move the HTTP client, retries, redirect rule and certificate check out of `copyparty.rs` into `fm-net/src/http.rs` and `tls.rs`.
2. Let each protocol declare its form fields and draw the dialog from that list, as Wharf's `ConnectionType` does.
3. Give a connection a random id that never changes, plus options for its protocol. Migrate old entries from the address id, including their secrets.

| Order | Protocol | Rust route | Reused | Form fields | Test server in CI |
| --- | --- | --- | --- | --- | --- |
| 1 | WebDAV | Own client on `reqwest`, `quick-xml` 0.43 for PROPFIND, `digest_auth` 0.4 or own Digest | All of copyparty's HTTP: ranged GET, retries, trust. Listing and login are new | Address, user, password, start folder | The copyparty that already runs in `.github/servers.sh` speaks WebDAV on the same port. Add `rclone serve webdav --user --pass` for a second dialect |
| 2 | SMB 2 and 3 | `smb2` 0.46 behind our own `Remote`. Writing SMB signing and encryption ourselves is not realistic | SFTP's pattern of many reads in flight, session reuse, idle disconnect | Host, share (lookup), user (blank is guest), password, domain, start folder, port 445 | Samba in a container, one public and one private share, signing required |
| 3 | S3 compatible | Own client on `reqwest`. `rusty-s3` 0.12 signs requests, but has no CopyObject, so that request is signed by us | HTTP from step 1, ranged GET | Provider, access key, secret key, bucket (lookup, blank is all), then the provider's own fields below | SeaweedFS (`weed mini`), plus a small fake that checks signatures. MinIO stopped publishing community images in October 2025 ([report](https://www.gigazine.net/gsc_news/en/20251023-minio-stops-distributing-free-docker-images)) |
| 4 | FTP and FTPS | `suppaftp` 13.1 with rustls. A small own client is possible if TLS session reuse fails | Trust pins from step 1, a connection pool of 3, blocks larger because each seek opens a new data connection | Host, security (explicit, implicit, none), port (blank is 21 or 990), user (blank is anonymous), password, start folder | copyparty with `--ftp`, `pyftpdlib` for FTPS, and vsftpd with its default session reuse check |
| 5 | rclone remotes | The user's own `rclone` started as `rclone rcd --rc-serve` on a random local port with a random login. `config/listremotes`, `operations/list`, reads from `/[remote:path]/file` ([docs](https://rclone.org/rc/)) | HTTP from step 1 | Remote (list), start folder, path of the rclone program | rclone with a local folder and a `crypt` remote |
| 6 | Nextcloud extras | WebDAV plus Login Flow v2: the browser opens, the app receives its own password ([docs](https://docs.nextcloud.com/server/latest/developer_manual/client_apis/LoginFlow/index.html)). Previews from the server | WebDAV | Address, then a "Sign in with the browser" button | Nextcloud container, run weekly because it starts slowly |
| 7 | OneDrive, Dropbox, then Google Drive | Own clients with PKCE login in the browser. Google's restricted scope needs a review, so rclone covers it until then | HTTP, browser login from step 6 | Sign in button, start folder | Recorded answers. No live accounts in CI |

NFS: skip. The operating system mounts it and FastMedia sees a folder.

S3 provider presets, taken from Wharf's working values:

| Provider | Endpoint | Region | Addressing |
| --- | --- | --- | --- |
| Cloudflare R2 (first in the list) | `https://{account id}.r2.cloudflarestorage.com` | `auto` | path |
| Amazon S3 | `https://s3.{region}.amazonaws.com` | default `us-east-1` | virtual host |
| Backblaze B2 | `https://s3.{region}.backblazeb2.com` | required, such as `us-west-004` | path |
| Wasabi | `https://s3.{region}.wasabisys.com` | default `us-east-1` | path |
| MinIO | typed | default `us-east-1` | path |
| Custom | typed | default `us-east-1` | a switch, path by default |

Notes for the developers:

- WebDAV: Nextcloud's address ends in `/remote.php/dav/files/<user>/`. If the user types only the host, try that path. Read `getlastmodified` and `getetag` as the version. Some servers answer a ranged GET with 200 and the whole file, which must count as "no range support" and stop films from being read again and again.
- SMB: Wharf's SMB was never run against a real server, so take its design and not its tests as proof.
- S3: folders are key prefixes. Listing comes in pages of 1,000, so this backend needs the partial listing row in section 3. A clock that is wrong by more than 15 minutes fails every request and deserves its own text.
- FTP: `MLSD` first, then `LIST`. Read FTP films in large blocks.
- rclone: stop the child process when the app ends, also after a crash.

## 5. Settings these features need

| Key | Default | Choices |
| --- | --- | --- |
| `cache.originals_limit_mb` | 5120 | 0 (off), 1024, 5120, 20480, 51200, typed |
| `cache.thumbs_limit_mb` | 1024 | 256, 512, 1024, 4096 |
| `cache.keep_listings` | true | on, off |
| `remote.reconnect` | true | on, off |
| `remote.idle_disconnect_minutes` | 5 | 1, 5, 15, never |
| `remote.find_servers` | true | on, off |
| `remote.warn_plain_http` | true | on, off |
| `remote.server_previews` | true | on, off |
| `remote.thumbs_without_server` | `embedded_and_small` | `embedded`, `embedded_and_small`, `all`, `off` |
| `remote.video_thumbs` | `server` | `server`, `always`, `off` |
| `remote.read_ahead_pictures` | 2 | 0 to 10 |
| `remote.use_ssh_agent` | true | on, off |
| `remote.use_ssh_config` | true | on, off |
| `remote.rclone_path` | empty (search `PATH`) | file |
| `video.network_cache_mb` | 150 | 64, 150, 300, 500 |
| `video.network_back_mb` | 50 | 0, 50, 120 |
| `video.network_retry_minutes` | 2 | 0, 2, 10 |
| `transfers.max_concurrent` | 2 | 1 to 4 |
| `transfers.conflict` | `ask` | `ask`, `skip`, `replace`, `keep_both` |
| `transfers.folder` | Downloads of the user | folder, or ask each time |
| `transfers.keep_finished` | true | on, off |
| `transfers.notify` | true | on, off |
| `files.confirm_remote_delete` | true | on, off |

Per connection, in `connections.toml`: `cache_files` (true), `read_only` (false), `pinned` and `order`, `certificate` (the approved fingerprint).

Trusted certificates and host keys need a list with Remove. Cache needs a size and a Clear button per place and per kind.

## 6. Build batches

Batches in one wave touch different files and can run side by side. A wave starts when the one before it is merged. Three files are shared by nature: `fm-config/src/settings.rs`, the module lists (`mod.rs`, `lib.rs`) and `.github/servers.sh`. Add all keys of section 5 to `settings.rs` in one change before wave 1, and keep other edits there to added lines.

### Wave 1

R1. First connection form (M). Owns `fm-shell/src/places/{form,dialog,pick}.rs`, `fm-config/src/connections.rs`, `fm-engine/src/remotes.rs`. Pasted addresses, `host:port`, key file picker, password kept on edit, stable id with migration, the per connection fields of section 5, certificate wording in the trust dialog, cache question on remove.
- Check: `nas:3923`, `[::1]:3923`, `http://u:p@nas:3923/x` and `sftp://nas` each fill the right fields in a unit test.
- Check: changing the port of a saved connection and pressing Test succeeds without typing the password.

R2. HTTP, certificates and error causes (M). Owns `fm-net/src/{copyparty,http,tls,probe,access,net}.rs`, `fm-core/src/error.rs`. Shared HTTP layer, certificate pin, redirect to HTTPS, limited accounts, ban text. Agree the fields of the "untrusted" error with R1 first.
- Check: a copyparty with its default self signed certificate is approved once and opens after a restart; a changed certificate asks again.
- Check: an account with rights on one subfolder sees that folder at the root, in a test against the real server.

R3. Films over a network (M). Owns `fm-vfs/src/remote/blocks.rs`, `fm-video/src/player.rs`, `fm-shell/src/viewer/video.rs`, `fm-mpv-sys/src/stream.rs`. Cache sizes, loaded part on the timeline, waiting through a dropped network, subtitle files next to the film.
- Check: stop the server for 30 s during a film, start it again, and playback goes on from the same second.
- Check: after twenty seeks the server has at most two open requests, and an `.srt` with the same name is offered as a track.

R4. Thumbnails, EXIF and models (M). Owns `fm-engine/src/thumbs/`, `fm-engine/src/media_thumbs.rs`, `fm-shell/src/info.rs`, `fm-shell/src/viewer/model.rs`.
- Check: an SFTP folder of 24 MP JPEG files shows thumbnails while reading under 300 KB per file.
- Check: a film on copyparty has a thumbnail, and a GLB on SFTP opens.

R5. Reconnect and stored listings (M). Owns `fm-vfs/src/remote.rs`, `fm-vfs/src/listings.rs`, `fm-shell/src/places/mod.rs`, `fm-shell/src/browser/`. Also the texts in `explain()` for the errors of R2, and listings that arrive in parts.
- Check: with the server stopped, a visited folder opens with "Checked ... ago" and cached pictures open.
- Check: the place turns to connected within 20 s of the server starting, without a click.

R6. Transfer queue and Save a copy (L, split at the queue's API). Owns `fm-vfs/src/storage.rs`, `fm-engine/src/transfers/`, `fm-db/`, `fm-shell/src/commands/files.rs`, a new transfers panel. The write half of `Storage` is added with a local implementation, and a separate write trait for servers in `fm-vfs/src/remote/write.rs` that answers "unsupported" until wave 2. The status bar text goes in after R5.
- Check: a 2 GB file saved from copyparty survives a server restart and an app restart, and its hash matches.
- Check: a conflict asks once, and "Keep both" with "Apply to all" asks no more.

### Wave 2

R7. copyparty writing and extras (M). Owns `fm-net/src/copyparty.rs`, `fm-shell/src/commands/{files,share}.rs`, `fm-shell/src/browser/`. Upload, up2k, rename, new folder, delete, copy, zip, share links, search query, files dropped on a folder, and the menu entries that R8 and R9 use too.
- Check: upload, rename, copy and delete pass the storage contract tests on the real server, and an upload that is cut resumes.
- Check: a share link with a password and one day of life opens in a browser and can be revoked.

R8. SFTP completion (M). Owns `fm-net/src/sftp.rs`. Agent, `~/.ssh/config` with jump host, idle disconnect, writing, listing in parts.
- Check: a host alias with `ProxyJump` and a key held only by the agent connects with no password field filled.
- Check: the server shows no session six minutes after the last use, and the next click works.

R9. Field driven form and WebDAV (M). Owns `fm-net/src/webdav.rs`, `places/{form,dialog}.rs`, `connections.rs`. Also the start folder picker, the plain HTTP notice and the text about saved passwords.
- Check: read, write and list pass the contract tests against copyparty's WebDAV and `rclone serve webdav`, with Basic login; Digest passes against a small test server.
- Check: a new protocol needs no change in `dialog.rs`, shown by a test protocol with two fields.

R10. Going places (M). Owns `fm-shell/src/sidebar.rs`, `fm-shell/src/commands/places.rs`, `fm-net/src/discover.rs` with `mdns-sd` 0.23. Ctrl+G, copy address, order, pins, servers found on the network.
- Check: Ctrl+G with a pasted copyparty address opens the add dialog with every field filled, or the folder when the server is known.
- Check: a service announced on the test network appears under "Found" within 5 s and disappears when it stops.

R11. Cache page and Keep offline (M). Owns `fm-vfs/src/remote/originals.rs`, `fm-cache/`, `fm-shell/src/pages/storage.rs` or the place the settings design gives it. Also the list of trusted servers and "Do not cache this place". The tick on cached cells goes in after R7, the sidebar entries after R10.
- Check: sizes on the page match the disk within 1 percent, and clearing one place leaves the others.
- Check: a pinned folder opens with the server off after the cache was filled past its limit.

R12. Position, continue list and priorities (M). Owns `fm-engine/src/policy.rs`, `fm-engine/src/history.rs` (new), `viewer/video.rs`. Reading ahead pauses while a film plays; positions are stored through `fm-db`. Second subtitle track and screenshots belong here too.
- Check: a film on a server resumes at the same place after the app was closed.
- Check: during a film no picture is read ahead, shown by the server log.

### Wave 3

Each protocol here is one new file, a field list, a line in the registry and a block in `servers.sh`.

R13. SMB (L). Owns `fm-net/src/smb.rs`.
- Check: contract tests pass on Samba with signing required, as guest and with a password, and the share list fills the lookup.
- Check: a 4 GB film seeks to its end within 2 s on the local network.

R14. S3 (L). Owns `fm-net/src/s3/`.
- Check: contract tests pass on SeaweedFS with 2,500 objects in one folder, and presets give the endpoints of section 4 in unit tests.
- Check: wrong access key, wrong secret, wrong region and missing bucket show four different texts.

R15. FTP and FTPS (M). Owns `fm-net/src/ftp.rs`.
- Check: contract tests pass on copyparty's FTP and on an FTPS server with a self signed certificate that was approved.
- Check: vsftpd with `require_ssl_reuse=YES` either works or shows a text that names the setting.

R16. Search and wall (L). Owns `fm-engine/src/search/`, `fm-shell/src/search/`. One query per copyparty with an index, a folder walk elsewhere.
- Check: a name found on two servers appears in one list, and closing the search stops all walks within a second.
- Check: a wall of 10,000 pictures in nested folders scrolls without loading what is off screen.

R17. rclone remotes (M). Owns `fm-net/src/rclone.rs`.
- Check: remotes from the user's rclone configuration are listed and a film on a `crypt` remote seeks.
- Check: no rclone process is left after the app is closed or killed.

R18. Zip and tar as folders (L). Owns `fm-vfs/src/archive/`.
- Check: a picture inside a 5 GB zip on SFTP opens after reading less than 5 MB plus the picture.
- Check: next and previous work inside the archive, and Save a copy extracts one file.

R19. Files to other programs (M). Owns `fm-platform/`, `fm-shell/src/commands/open_with.rs`, `fm-engine/src/folder_size.rs`. Copy to the clipboard, open with, finished notification, folder size and details.
- Check: three files copied from SFTP paste into Explorer, Finder and a Linux file manager.
- Check: a large file opened with another program shows progress first and opens from the cache the second time.

PDF on servers waits for local PDF support and is then a one line change in `is_remote_file` plus a test.

After wave 3: Nextcloud sign in and previews, comics, OneDrive and Dropbox, episodes, storage analyser.

### Test runs

Wave 1 should also run copyparty and an SSH server on the Windows and macOS runners. Both start from Python and the system's OpenSSH without a container. Samba, SeaweedFS and vsftpd stay on Linux.
