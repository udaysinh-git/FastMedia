# Platform integration, packaging, CI and safety

Checked on 2026-12-27. Crate versions come from the crates.io API, release and star data from the GitHub API, both on that day. Nothing was compiled or run. "Unverified" marks general knowledge or a claim whose source could not be read. Licence and patent notes are a reading of public pages and are not legal advice.

This file builds on 01, 02 and 03 in this folder and on `docs/design/ui-spec.md`. It does not repeat their decoder choices.

## 1. Recommendations

| Topic | Recommendation | Reason |
|---|---|---|
| Project licence | `MIT OR Apache-2.0` | Fits every library picked in round one while libmpv stays a separate LGPL file |
| Licence checks | cargo-deny on every PR, cargo-about for the notices file | Both are active, and Zed uses cargo-about the same way |
| RAR | Leave the UnRAR code out of official builds | Its licence is not open source, and that would block free code signing |
| HEVC and VVC | Leave the software decoders out of the default download, use OS decoders for HEIC, offer a full media library as a separate download | Access Advance says downloaded HEVC software needs a licence |
| Windows package | Inno Setup installer per user, portable zip, MSIX in the Microsoft Store | No admin rights, and the Store signs for free |
| Windows signing | Apply to SignPath Foundation after the first public release. Certum as plan B | Free, and Azure signing for individuals is limited to the US and Canada |
| macOS package | arm64 `.app` in a dmg. Developer ID (99 USD a year) before any public macOS release | Homebrew disabled casks that fail Gatekeeper in September 2026 |
| Intel Mac | Separate x86_64 build, only if users ask | macOS 27 drops Intel, and a universal binary doubles the download |
| Linux package | AppImage first, then Flatpak, plus an AUR package | One file for every distro, then the store most desktops use |
| Linux baseline | Build in an `ubuntu:22.04` container (glibc 2.35) | GitHub retires the 22.04 runner in April 2027 |
| Updates | Manual check at first. Later a small updater with minisign signatures | Package managers handle most users, and signature checks must be under our control |
| Release automation | Hand written workflows with short scripts | No Rust tool covers dmg, AppImage, Inno Setup and a bundled libmpv together |
| CI split | Fast PR checks under 10 minutes, packaging on `main`, nightly and tags | Keeps feedback quick on free runners |
| Local work | `cargo check` with 4 jobs, no release builds | Fits 16 GB. CI does the rest |
| Untrusted files | C and C++ decoders in a restricted worker process, pure Rust decoders in the app at first with limits | The memory bugs are in the C code, and the first image must not wait for a process |
| Video | Design the backend so that it can move into its own process, and move it before remote places ship | FFmpeg is the largest attack surface |
| Crash reports | Local file, sent only by the user | No telemetry |
| Translations | Fluent | Handles plurals and word order |
| Accessibility | Choose a toolkit that already ships AccessKit | Retrofitting it is large work. iced still has none merged |

## 2. Licence

### 2.1 The choice

| | MIT OR Apache-2.0 | MPL-2.0 | GPL-3.0-or-later |
|---|---|---|---|
| libmpv and FFmpeg, LGPL builds, loaded dynamically | Allowed, with LGPL duties | Allowed | Allowed |
| GPL builds of libmpv (Homebrew, many distros) | The combined program falls under the GPL when we ship them together | Same | No extra effect |
| rawler (LGPL-2.1, linked statically by Rust) | Allowed. Users must be able to relink, which public source and `Cargo.lock` make possible | Allowed | Allowed |
| UnRAR | Legal, but a closed component in the package | Same | Conflict (unverified, a widely held reading) |
| Others can reuse our crates | Yes | Yes, with file level copyleft | Only GPL compatible projects |
| Prevents closed forks | No | Changed files stay open | Yes |

Comparable apps are split. oculante and Rio are MIT, Alacritty, Lapce and Spacedrive are Apache-2.0, and nomacs, qView, qimgv and IINA are GPL-3.0.

Pick `MIT OR Apache-2.0`, the usual Rust pair. The Apache text adds a patent grant from contributors. 01 found that maintained, permissively licensed viewers are rare, so the choice is also a point of difference. If stopping closed copies matters more to the owner, GPL-3.0-or-later is the consistent alternative. Changing later needs agreement from every contributor, so decide before accepting the first outside pull request.

### 2.2 Duties toward LGPL parts

- mpv's own notes say `-Dgpl=false` leaves out the GPL files, that the switch alone is no licence grant, and that a GPL FFmpeg makes the result GPL (https://github.com/mpv-player/mpv/blob/master/Copyright). Build both with GPL off, and record the configure flags in the release.
- Follow FFmpeg's checklist: separate shared library, exact source published next to the binary, credit in the about page (https://ffmpeg.org/legal.html).
- Keep libmpv and FFmpeg as files the user can replace. On macOS a replaced dylib breaks the signature, so document the `codesign --force --sign -` step for people who do it.
- Attach a `fastmedia-media-sources-<version>.tar.zst` with the pinned sources and build scripts to each release that ships those libraries.
- List rawler, libheif and any other LGPL crate in the notices with a link to its source.

### 2.3 Avoid

| Component | Licence | Action |
|---|---|---|
| `heic`, `zentone`, `mupdf` | AGPL-3.0 | Ban in cargo-deny |
| `jpegxl-rs`, `birdcage` | GPL-3.0-or-later | Ban in cargo-deny |
| `unrar`, `unrar_sys` | UnRAR licence | Ban by default. Use an installed `unrar` or `7z` program when present. libarchive (BSD) also reads RAR (unverified for RAR5 and solid archives) |
| `hakoniwa` (sandbox) | LGPL-3.0 with linking exception | Allowed, but section 9 does not need it |
| FDK-AAC, OpenSSL inside FFmpeg | Listed by FFmpeg as incompatible with the GPL (https://github.com/FFmpeg/FFmpeg/blob/master/LICENSE.md) | Leave out. FFmpeg has its own AAC decoder |

The UI spec picks Source Sans 3 (SIL OFL) and Phosphor (MIT). Ship each licence text, and keep the font files unmodified because of the reserved font name rule named in the spec.

### 2.4 Tools

- cargo-deny 0.22.3 (2026-12-03) checks licences, advisories, duplicate crates and sources. There is an official action, v2.1.5 (https://github.com/EmbarkStudios/cargo-deny-action).
- cargo-about 0.9.3 (2026-10-26) writes the third party notices. It only sees Rust crates. Append a hand kept file for libmpv, FFmpeg, dav1d, libass, fonts and icons.
- Zed's accepted list is a good starting point and states that AGPL should not be added (https://github.com/zed-industries/zed/blob/main/script/licenses/zed-licenses.toml).
- cargo-auditable 0.7.8 puts the dependency list in the binary, so a released file can be checked for advisories later.

Starting `deny.toml`:

```toml
[licenses]
allow = ["MIT", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "BSD-2-Clause",
         "BSD-3-Clause", "ISC", "Zlib", "0BSD", "BSL-1.0", "CC0-1.0",
         "MPL-2.0", "Unicode-3.0", "CDLA-Permissive-2.0"]
exceptions = [
  { crate = "rawler", allow = ["LGPL-2.1"] },
  { crate = "libmpv2", allow = ["LGPL-2.1"] },
  { crate = "libmpv2-sys", allow = ["LGPL-2.1"] },
]

[bans]
deny = [{ crate = "unrar" }, { crate = "heic" }, { crate = "zentone" },
        { crate = "mupdf" }, { crate = "jpegxl-rs" }]

[sources]
unknown-registry = "deny"
unknown-git = "deny"
```

The exact SPDX strings for the LGPL crates have to be copied from their manifests.

### 2.5 Patents

New facts since round one:

- The Access Advance FAQ says that in general HEVC software downloaded by users requires a licence, that some cases do not, and that one should ask (https://accessadvance.com/faq/). Its July 2026 overview lists a rate line for "HEVC Software" starting at 1.00 USD per copy in region 1 and 0.50 USD in region 2, and names software sold separately from a device as due (https://accessadvance.com/wp-content/uploads/2025/07/HEVC-Advance-Program-Overview-July-2026.pdf). Neither page repeats the 2016 waiver for free software that 02 found, so do not rely on that waiver.
- Via LA's H.264 terms start charging above 100,000 units a year per legal entity (https://www.via-la.com/licensing-2/avc-h-264/avc-h-264-license-fees). A licence still has to be signed. The remaining life of the H.264 patents is unverified.
- AAC terms for free software: unverified.
- Dolby Vision, Atmos and the Dolby names: never use the logos or claim certification. libplacebo converts Dolby Vision for ordinary displays, which 02 covers. Whether that conversion needs a licence is unverified.

What others do:

| Project | Practice |
|---|---|
| Fedora | Its FFmpeg build turns off the h264, hevc, vc1 and vvc decoders and uses OpenH264. Mesa's hardware decoding for H.264, H.265 and VC-1 was also turned off (https://packages.fedoraproject.org/pkgs/ffmpeg/ffmpeg-free/index.html, https://itsfoss.com/news/fedora-drops-vaapi-codec/) |
| Firefox | HEVC goes through the platform: Media Foundation on Windows, with the paid Store extension when Windows lacks it, and VideoToolbox on macOS (https://bugzilla.mozilla.org/show_bug.cgi?id=1842838, https://bugzilla.mozilla.org/show_bug.cgi?id=1924066) |
| Flatpak runtime | Patented codecs live in a separate `codecs-extra` extension that a user can block (https://lwn.net/Articles/1015408) |
| mpv builds, IINA | Ship FFmpeg with all decoders. IINA's build downloads prebuilt universal libraries from its own site (https://github.com/iina/iina/blob/develop/other/download_libs.sh) |
| VLC | Ships everything and argues from French law (02, section 7.2) |
| OBS, HandBrake | Publish free binaries that include H.264 and HEVC encoders (unverified, general knowledge) |

No record of a pool suing a small non-commercial player was looked for, so the practical risk is unknown.

Hardware decoding does not remove the software decoder. FFmpeg's `configure` makes `hevc_d3d11va`, `hevc_d3d12va`, `hevc_vaapi`, `hevc_videotoolbox`, `hevc_vulkan` and `hevc_nvdec` select `hevc_decoder` (https://github.com/FFmpeg/FFmpeg/blob/master/configure). A build without the HEVC decoder therefore also loses those paths. The wrappers `hevc_cuvid`, `hevc_qsv` and `hevc_amf` do not select it, but each covers one GPU vendor. FFmpeg has Media Foundation encoders and no Media Foundation decoders.

Options:

| Option | Effect | Cost |
|---|---|---|
| A. Ship everything | Works on the first try, like VLC and IINA | Our binaries carry the full HEVC and VVC exposure |
| B. Ship no HEVC or VVC, use OS decoders | Least exposure | HEIC through ImageIO on macOS and WIC plus the HEVC extension on Windows is modest work. HEVC video needs our own Media Foundation and VideoToolbox player path, which is large |
| C. Default library without HEVC and VVC, full library as a separate download on click | Default installer stays clean and smaller, and users can still play phone videos | Two media builds. The project still distributes the full build, so exposure is reduced and not removed |

Recommend C, with OS decoders tried first for HEIC. Distro packages use the distro's libmpv and leave the question to the distro. Get advice before any paid version. The owner should decide this, because option A gives a clearly better first run for iPhone files.

## 3. Windows

### 3.1 File associations without admin rights

Write per user keys. Microsoft documents that the capabilities path may be under `HKEY_CURRENT_USER` (https://learn.microsoft.com/en-us/windows/win32/shell/default-programs).

```
HKCU\Software\Classes\FastMedia.Image\shell\open\command   = "...\fastmedia.exe" "%1"
HKCU\Software\Classes\.jpg\OpenWithProgids                 FastMedia.Image = ""
HKCU\Software\Classes\Applications\fastmedia.exe\SupportedTypes
HKCU\Software\FastMedia\Capabilities\FileAssociations      .jpg = FastMedia.Image
HKCU\Software\RegisteredApplications                       FastMedia = Software\FastMedia\Capabilities
```

Then call `SHChangeNotify(SHCNE_ASSOCCHANGED)`.

- An app cannot make itself the default since Windows 8. Open `ms-settings:defaultapps?registeredAppUser=FastMedia`, which goes straight to our page on current Windows 11 (https://learn.microsoft.com/en-us/windows/apps/develop/launch/launch-default-apps-settings). This matches the notice planned in the UI spec.
- Writing the protected `UserChoice` key by copying its hash is what malware does. Never do it.
- Use one ProgID per media group (image, video, audio, 3D), each with its own icon and `FriendlyTypeName`.
- The installer writes the keys. The portable build offers "Register with Windows" in settings, and "Remove registration" next to it.
- For a plain command verb, Explorer starts one process per selected file (unverified). The UI spec wants five selected files to open as one set. Either collect arguments that arrive within about 150 ms in the first process, or implement a `DropTarget` or `DelegateExecute` handler. Start with the first.
- The top level Windows 11 context menu needs a package identity. Zed ships a small appx plus a DLL for it (https://github.com/zed-industries/zed/blob/main/crates/zed/resources/windows/zed.iss). Skip it: "Open with" is enough.

### 3.2 Single instance

Do this as the first step in `main`, before the GPU, fonts or settings:

1. Create a named mutex that includes the user's session.
2. If it exists, connect to a named pipe, send the working directory, the arguments and a protocol version, call `AllowSetForegroundWindow` for the owner process, and exit.
3. If the pipe does not answer within 200 ms, start a normal window.

`interprocess` 2.4.11 (2026-11-30, 0BSD or Apache-2.0) covers named pipes and Unix sockets. The `single-instance` crate has had no release since 2021 and forwards nothing. The named pipe needs an access list that allows only the current user.

### 3.3 Shell features

| Feature | How | When |
|---|---|---|
| Jump list | Set an explicit AppUserModelID on the process and the Start menu shortcut. Files opened through Explorer reach Recent by themselves, and `SHAddToRecentDocs` covers the rest (https://learn.microsoft.com/en-us/windows/win32/shell/taskbar-extensions). Skip it for remote and history-excluded folders | v1 |
| Media keys | System Media Transport Controls | v1, see 01 |
| Thumbnail handler | COM DLL with `IThumbnailProvider` and `IInitializeWithStream`. With a stream it runs in an isolated process by default (https://learn.microsoft.com/en-us/windows/win32/shell/building-thumbnail-providers) | Later. JXL, HEIC and GLB are the useful formats |
| Preview handler | COM DLL in `prevhost.exe`, at low integrity by default (https://learn.microsoft.com/en-us/windows/win32/shell/preview-handlers) | Later |

Build a handler as its own small crate with pure Rust decoders. Loading libmpv or the UI into Explorer's helper process would be slow and fragile.

### 3.4 Manifest and window

- Embed a manifest with `embed-manifest` 1.5.1 or `winresource` 0.1.34: per monitor DPI v2, UTF-8 code page, Common Controls v6, `asInvoker`, `longPathAware`.
- `longPathAware` works only when the machine also has `LongPathsEnabled` set to 1 (https://learn.microsoft.com/en-us/windows/win32/fileio/maximum-file-path-limitation). Windows does not set it by default (unverified for new installs). Convert absolute paths to the `\\?\` form for our own file calls so that long paths work everywhere, and strip the prefix for display and for shell calls.
- The UI spec draws its own title strip. Still set `DWMWA_USE_IMMERSIVE_DARK_MODE` (value 20), so the system frame, the window menu and first frame are dark (https://learn.microsoft.com/en-us/windows/apps/desktop/modernize/ui/apply-windows-themes).
- Snap layouts on a custom maximise button need the window to answer `WM_NCHITTEST` with `HTMAXBUTTON` (unverified here, documented by Microsoft). Check this in the toolkit study.

### 3.5 Package formats

| Format | Admin | Signing | Good | Bad |
|---|---|---|---|---|
| Inno Setup 7.1.1 | No, with `PrivilegesRequired=lowest` | Optional | Simple script, used by Zed and WezTerm, silent install for winget | Windows only tool. Check its terms before any commercial use |
| NSIS | No | Optional | Small, produced by cargo-packager and Tauri | Its script language is harder to maintain |
| MSI (WiX) | Usually yes | Optional | Company deployment. Alacritty, Lapce and Rio ship it | More work for per user installs |
| MSIX | No | Required outside the Store. Free signing inside | Clean uninstall, Store updates | Package rules on file system and registry, separate identity |
| Portable zip | No | Optional | Expected by users of FastStone and IrfanView | No associations until registered |

Ship Inno Setup and the portable zip from the first release. Add the Store MSIX when the app is stable. Add an MSI only if companies ask.

Package managers:

- winget accepts exe, MSI, MSIX and zip archives with portable programs, requires a silent install, and runs malware scans (https://github.com/microsoft/winget-pkgs/blob/master/doc/Policies.md). The policy page does not name a signature requirement, though an unsigned exe may be flagged by the scan (unverified). Automate updates with `wingetcreate` or winget-releaser.
- Scoop's main bucket excludes GUI tools (https://github.com/ScoopInstaller/Scoop/wiki/Criteria-for-including-apps-in-the-main-bucket). The Extras bucket is the place for the portable zip.

### 3.6 SmartScreen and signing

Microsoft's page of August 2026 states (https://learn.microsoft.com/en-us/windows/apps/package-and-deploy/smartscreen-reputation):

- Store apps never show the warning.
- EV certificates no longer skip it. OV, EV and Artifact Signing all start without reputation.
- Reputation can take several weeks and hundreds of clean installs.
- An unsigned file starts from zero with each version. A signed one can inherit trust from its certificate.
- Smart App Control blocks unsigned files that have no reputation, whatever their origin.

The Velopack docs still say EV and Azure signing give instant reputation (https://docs.velopack.io/packaging/signing). Trust the Microsoft page.

| Option | Cost | Who can use it | Notes |
|---|---|---|---|
| Microsoft Store MSIX | Free for individuals, in nearly 200 markets (https://learn.microsoft.com/en-us/windows/apps/publish/whats-new-individual-developer) | Individual with ID and selfie check | Microsoft signs MSIX. A Store listing of an exe or MSI still needs our own certificate on every PE file (https://learn.microsoft.com/en-us/windows/apps/publish/publish-your-app/msi/app-package-requirements) |
| SignPath Foundation | Free | Open source projects it accepts | Publisher shown is SignPath Foundation. Conditions below |
| Azure Artifact Signing | From 9.99 USD a month | Individuals only in the US and Canada. Organisations in a longer list of countries (https://learn.microsoft.com/en-us/azure/artifact-signing/quickstart, updated 2026-11-20) | Works from GitHub Actions, no hardware token |
| Certum Open Source, cloud | 49 EUR on the shop page (https://shop.certum.eu/open-source-code-signing-on-simplysign.html) | Any individual with ID, a utility bill and a public project page (https://support.certum.eu/en/code-signing-required-documents/) | Certificate shows "Open Source Developer" and the person's legal name. Validity is at most 459 days since February 2026. Signing from CI needs a workaround for the SimplySign login (unverified) |

SignPath conditions that affect our design (https://signpath.org/terms):

- Every component must have an OSI approved licence. This rules out UnRAR in the package.
- The project must already have a release in the form to be signed. So the first release goes out unsigned.
- Each release needs a manual approval, and all team members need two factor login.
- The website needs a page called "Code signing policy" with the required credit line and roles, and a privacy statement.
- We may sign only our own binaries. libmpv built from upstream source by us is a grey area. Unsigned upstream DLLs may sit inside a signed package, though they ask for as much signed content as possible.
- The software must offer uninstallation, and any data transfer needs disclosure.

Plan: release 0.1 as unsigned zip and installer with checksums and attestations, apply to SignPath at once, publish the MSIX in the Store. Use Certum if SignPath declines.

## 4. macOS

### 4.1 App bundle and opening files

- `Info.plist` needs `CFBundleDocumentTypes` with `LSItemContentTypes`, `CFBundleTypeRole` Viewer and `LSHandlerRank` Alternate, so FastMedia appears in "Open With" without taking over. Use system types such as `public.jpeg`, `public.heic`, `public.mpeg-4`, and `UTImportedTypeDeclarations` for types macOS may not know, such as GLB, PLY and SPZ.
- Finder sends files as an Apple event after launch. Command line arguments stay empty. winit registers no application delegate and documents how an app adds its own with `application:openURLs:` (https://github.com/rust-windowing/winit/blob/v0.30.x/src/platform/macos.rs). GPUI and others have their own hook, to be confirmed for the chosen toolkit.
- The event may arrive after the window would normally open. Wait for it for a few milliseconds before deciding to show the Library page, or users will see a flash of the browser on each double click.
- macOS keeps one instance by itself. `open -n` is the exception.

### 4.2 Quick Look

A thumbnail or preview extension is an app extension inside the bundle, runs in its own sandbox and is declared by content type (https://developer.apple.com/documentation/quicklookthumbnailing). macOS already shows the common formats and JXL. Useful additions are GLB, PLY splats and rare RAW files. Put it after v1. It needs a Swift or Objective-C shell around a Rust static library, and real signing (unverified for ad hoc builds).

### 4.3 Architectures

- macOS 27 has no Intel support, and Homebrew moved Intel to its lowest support tier in September 2026 with removal planned for September 2027 (https://brew.sh/2026/06/11/homebrew-6.0.0/).
- Rust moved `x86_64-apple-darwin` to tier 2 with host tools in 1.90 (https://github.com/rust-lang/rust/blob/master/RELEASES.md).
- GitHub has Intel runners `macos-15-intel` and `macos-26-intel`. macOS 15 images end on 29 November 2027 (https://github.com/actions/runner-images/issues/15456).

Ship arm64 only at first. If Intel is wanted, add a second dmg built natively on `macos-26-intel`. Zed also publishes one dmg per architecture. Skip `lipo`: every bundled dylib would also have to be universal.

Set `MACOSX_DEPLOYMENT_TARGET` for Rust and for all native libraries. 13.0 is a reasonable floor, and Zed uses 12.0.

### 4.4 Signing and notarisation

- The Apple Developer Program costs 99 USD a year. Fee waivers are for nonprofits, schools and government bodies, so an individual project pays (https://developer.apple.com/programs/whats-included/).
- Sign from the inside out: dylibs, helper programs, main program, bundle. Use the hardened runtime and a timestamp, submit the dmg with `notarytool`, then staple. Zed's `bundle-mac` script is a complete example (https://github.com/zed-industries/zed/blob/main/script/bundle-mac).
- With the hardened runtime, loaded libraries must carry the same team ID or Apple's (unverified wording, from general knowledge). We sign libmpv ourselves, so the `disable-library-validation` entitlement is unnecessary. A media library downloaded later (option C in 2.5) must be signed by us as well.
- `rcodesign` (apple-codesign 0.29.0) can sign from Linux, but its last release was November 2024. Use Apple's tools on a macOS runner.

Shipping without notarisation:

- Apple Silicon needs at least an ad hoc signature. A test on macOS 26.6 found that fully unsigned apps were blocked in every setting, while ad hoc signed apps could be allowed (https://eclecticlight.co/2026/08/11/how-can-you-run-code-that-hasnt-been-notarised/).
- The user sees that Apple cannot check the app, with "Move to Trash" and "Done". To continue, they open System Settings, Privacy & Security, and click "Open Anyway" (https://support.apple.com/en-us/102445).
- Homebrew's official cask list refuses such apps. The API shows `alacritty` and `qview` disabled on 2026-09-01 with the reason `fails_gatekeeper_check` (https://formulae.brew.sh/api/cask/qview.json). Our own tap would still work, but since Homebrew 6 users must mark a third party tap as trusted.

Pay the 99 USD when macOS becomes a public target. Until then publish ad hoc signed nightly builds for testers with the steps above.

### 4.5 dmg, cask and libmpv

- Create the dmg with `hdiutil` and an `/Applications` link, as Zed does. `create-dmg` 1.3.0 adds a background picture.
- The official cask needs a repository older than 30 days, and 75 stars, 30 forks or 30 watchers. A submission by the repository owner needs 225 stars, 90 forks or 90 watchers (https://docs.brew.sh/Package-Acceptance-Policy).
- Homebrew's own mpv formula is GPL-2.0-or-later, so its bottles cannot be bundled in our LGPL plan (https://formulae.brew.sh/api/formula/mpv.json). Build libmpv, FFmpeg, libplacebo and libass ourselves with the chosen flags.
- To collect dependencies, mpv ships `TOOLS/dylib_unhell.py` (https://github.com/mpv-player/mpv/blob/master/TOOLS/dylib_unhell.py). `macdylibbundler` does the same and was last changed in February 2024. Both rewrite install names, which breaks signatures, so sign afterwards.
- Place libraries in `Contents/Frameworks` with `@rpath` names, and load libmpv by absolute path inside the bundle. After bundling, a CI step should run `otool -L` on each file and fail on any path under `/opt/homebrew` or `/usr/local`.

## 5. Linux

### 5.1 Desktop integration

- Install `io.github.udaysinh_git.FastMedia.desktop` (final ID to be decided) with `MimeType=`, `Exec=fastmedia %F`, `StartupWMClass`, plus AppStream metainfo and icons. The Wayland `app_id` must match the desktop file name or the task bar shows a generic icon.
- `%F` passes all selected files to one process, so the Explorer problem from 3.1 does not exist here.
- Single instance: a socket in `$XDG_RUNTIME_DIR`. Forward `XDG_ACTIVATION_TOKEN` with the arguments, because Wayland refuses focus without it.
- AppImages do not register themselves. Offer "Add to applications menu" in settings, which writes the desktop file and icon to `~/.local/share`.

Thumbnails:

- The freedesktop thumbnail cache lives in `~/.cache/thumbnails`, with 128, 256, 512 and 1024 px folders and MD5 of the file URI as the name (https://specifications.freedesktop.org/thumbnail/latest-single/). Read it first and write to it for local files, so other programs benefit. Keep thumbnails of remote files in our own cache.
- A thumbnailer for GNOME is a small program plus a file in `/usr/share/thumbnailers` (unverified, the thumbnail specification does not cover registration). KDE needs a separate plugin. Leave both for later.

### 5.2 Formats

| Format | Verdict | Notes |
|---|---|---|
| AppImage | First | One file, no root. The current runtime is static and no longer needs libfuse2 (https://github.com/AppImage/type2-runtime), but it still mounts through FUSE. Bundle libmpv, libass and FFmpeg. Never bundle glibc, Mesa or Vulkan loaders |
| Flatpak on Flathub | Second | Best reach. Needs broad file access and a build from source, see below |
| AUR | Second | `fastmedia-bin` first, then a source package. Can use the system libmpv, which Arch builds as GPL |
| deb and rpm | On demand | Oculante, Lapce and Rio publish them. A deb with a bundled libmpv is simple. Distro library versions vary too much for one dynamic deb |
| Snap | Skip | Another sandbox with the same folder problem, mostly used on Ubuntu |
| tar.gz | First | Free by-product of the AppImage build, useful to packagers |

### 5.3 The folder problem in Flatpak

The file portal gives access to the files the user picked. A viewer opened on one photo also needs the rest of the folder. The portal pages do not promise access to neighbours (https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.FileChooser.html), and existing viewers do not rely on it. Read from their Flathub manifests on 2026-12-27:

| App | File access |
|---|---|
| Loupe, Eye of GNOME, Gwenview, qView, VLC | `--filesystem=host` |
| mpv | `--filesystem=host:ro` plus write access to pictures and videos |
| nomacs | `home`, `/media`, `/mnt`, `/run/media` |
| oculante | `home` |

Loupe's manifest says "Browse through photos" above that line (https://github.com/flathub/org.gnome.Loupe). Flathub wants the minimum and judges exceptions case by case (https://docs.flathub.org/docs/for-app-authors/requirements), and there is clear precedent for this one. Request `host`, since rename, delete and rotate need writing. Also support the reduced case: if the folder cannot be listed, show the single file and an "Allow access to this folder" button that opens the folder portal.

Other Flathub points:

- The app and its libraries must build from source with no network. `flatpak-cargo-generator` turns `Cargo.lock` into a source list.
- libmpv and libplacebo are extra modules. FFmpeg can come from the runtime.
- Flathub's submission policy restricts how the manifest is written and requires that a person opens and answers the pull request. Read it in full before starting. The owner should write the manifest and submit it by hand.

### 5.4 Wayland and X11

| Topic | State | Advice |
|---|---|---|
| Fractional scaling | winit has supported the Wayland protocol since January 2023 (https://github.com/rust-windowing/winit/issues/2637) | Size buffers in physical pixels. 100% zoom depends on it |
| Drag and drop on Wayland | Missing for years in winit. The issue was closed in August 2026 (https://github.com/rust-windowing/winit/issues/1881). winit 0.30.13 is from March 2026, so the feature is probably only in the 0.31 betas (unverified) | Check it in the toolkit decision |
| Decorations | GNOME draws none for apps | The spec's own title strip solves this |
| HDR | Needs a compositor with the colour management protocol, plus driver support | SDR on Linux first, as 02 says |
| Window position | Wayland does not allow apps to restore it | Restore size only |

X11 support costs little when the toolkit has it. Keep it.

### 5.5 glibc baseline

A binary built on a newer glibc fails on older systems. Ubuntu 22.04 has 2.35, Debian 12 has 2.36, Ubuntu 24.04 has 2.39 (versions unverified here). GitHub stops supporting the 22.04 image on 17 April 2027 (https://github.com/actions/runner-images/issues/14254), and `ubuntu-latest` moved to 26.04 in November 2026 (https://github.com/actions/runner-images/issues/14748).

Build releases on the `ubuntu-24.04` runner inside an `ubuntu:22.04` container. This keeps the baseline when the runner image goes away. `cargo-zigbuild` 0.25.1 can target an older glibc for Rust code, but the native libraries would still need the old environment. A musl build is unsuitable, because GPU drivers are glibc libraries loaded at run time.

## 6. Updates

| Tool | Version | Platforms | Signature check | Fit |
|---|---|---|---|---|
| `self_update` | 1.4.0, 2026-12-12 | All | Optional, ed25519 through zipsign, feature `signatures` | Replaces one binary. We ship several files |
| axoupdater | 0.10.3 | Follows dist installers | Runs the new installer. No own signature layer found | Only with dist, marked experimental (https://github.com/axodotdev/cargo-dist/blob/main/book/src/installers/updater.md) |
| cargo-packager-updater | 0.2.3, 2025-07-21 | NSIS, MSI, app, AppImage | Public key in the app, mandatory | Good design, slow maintenance |
| Velopack | 1.2.161, 2026-09-29 | All, Rust crate | Docs describe code signing only. No separate check of update packages was found | Active project. `vpk` needs the .NET 8 SDK on the build machine |
| Sparkle | 2.11.1, 2026-12-23 | macOS | EdDSA plus Apple signature | The standard on macOS (https://sparkle-project.org/documentation/) |
| WinSparkle | 0.9.4, 2026-07-21 | Windows | EdDSA | Downloads and runs our installer (https://github.com/vslavik/winsparkle) |

Plan:

1. MVP: "Check for updates" in settings, off by default as the UI spec says. It reads one small JSON file, shows the version and opens the release page.
2. v1: the same check can download the installer, verify a minisign signature with `minisign-verify` 0.3.2 and a public key compiled into the app, check the SHA-256 and that the version is newer, then start the installer. On macOS use Sparkle once the app is notarised.
3. Turn the updater off when installed by the Store, winget, Scoop, Homebrew, Flatpak or a distro. A build time or installer written `channel` value tells the app which it is.

Keep the minisign secret key as a GitHub environment secret with required approval, and an offline backup. Sign the JSON file too, with an expiry date, so that an attacker who controls the host cannot hold users on an old version. Ship a second public key from the start for rotation.

## 7. GitHub Actions

### 7.1 Runners and limits

Standard runners are free without a minute limit for public repositories. Larger runners are billed even there (https://docs.github.com/en/billing/concepts/product-billing/github-actions). Figures from https://docs.github.com/en/actions/reference/runners/github-hosted-runners:

| Label | CPU | RAM | Disk | Use |
|---|---|---|---|---|
| `ubuntu-slim` | 1 | 5 GB | 14 GB | Formatting, cargo-deny. Stops at 15 minutes |
| `ubuntu-24.04`, `ubuntu-26.04` | 4 | 16 GB | 14 GB | Main checks, Linux release |
| `ubuntu-24.04-arm` | 4 | 16 GB | 14 GB | Linux ARM64 |
| `windows-2025` | 4 | 16 GB | 14 GB | Windows x64 |
| `windows-11-arm` | 4 | 16 GB | 14 GB | Windows ARM64, native |
| `macos-26` (arm64) | 3 | 7 GB | 14 GB | macOS. The low memory limits parallel linking |
| `macos-26-intel` | 4 | 14 GB | 14 GB | macOS Intel |

A free account runs 20 jobs at once, of which 5 on macOS (https://docs.github.com/en/actions/reference/limits). Pin image names. The `-latest` labels moved on all three systems during 2026.

Small disks matter: a debug `target` folder of a GPU app can fill 14 GB. Set `debug = "line-tables-only"` and `CARGO_INCREMENTAL=0` in CI.

### 7.2 How long comparable projects take

Successful runs read from the GitHub API on 2026-12-27:

| Project | Workflow | Minutes |
|---|---|---|
| Alacritty | CI | 3 to 4 |
| Rio | Test | 7 to 15 |
| oculante | Tests, macOS check, Windows check | 11, 12, 19 |
| Lapce | CI | 5 to 31 |
| towavue | CI | 2 to 35 |
| zhongfly/mpv-winbuild | Full libmpv and FFmpeg build with its caches | 33 to 49 |

A 15 minute limit is realistic for checks with a warm cache. A cold cache or a release build with link time optimisation will exceed it.

### 7.3 Workflows

| Workflow | Trigger | Jobs | Target time |
|---|---|---|---|
| `ci.yml` | Pull request, push to `main` | fmt and cargo-deny on `ubuntu-slim`. clippy and tests on Linux. `cargo check` plus unit tests on Windows and macOS arm64 | 10 minutes warm |
| `package.yml` | Push to `main`, or a pull request with the label `build`, or manual with an `os` input | Release profile without LTO, installer, zip, dmg, AppImage, smoke test | 15 to 20 minutes per system |
| `nightly.yml` | Cron, only if `main` changed | Full matrix with ARM64, benchmarks, fuzzing for 20 to 30 minutes, dated pre-release | 40 minutes |
| `release.yml` | Tag `v*` | Full build with thin LTO, signing, notarisation, attestations, draft release | 60 minutes, plus approvals |
| `media-libs.yml` | Change in `native/`, or manual | libmpv, FFmpeg, dav1d, libass, libplacebo per OS and architecture | 60 minutes, rarely run |
| `advisories.yml` | Weekly | cargo-deny advisories, new FFmpeg and mpv versions | 2 minutes |

Details:

- Tests use cargo-nextest 0.9.154.
- `concurrency` with `cancel-in-progress` for pull requests saves queue time.
- One final job named `ci-ok` depends on all others. Make only that job required.
- Skip Rust jobs when only `docs/**` changed, while still reporting `ci-ok`.
- The smoke test opens a sample file of each type with `--exit-after-first-frame`, on a software GPU driver (WARP on Windows, Mesa lavapipe on Linux), and fails on a non-zero exit.
- Packages must be tested where build tools are absent. A clean `windows-2025` job that only downloads the zip finds missing DLLs.

### 7.4 Caching

- A repository gets 10 GB of cache. More is billed, and entries unused for 7 days are removed. A pull request reads caches from its base branch, and its own caches are visible only to itself (https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching).
- Use Swatinem/rust-cache v2.9.3 with `save-if: ${{ github.ref == 'refs/heads/main' }}`. Without that line, pull requests push out the useful caches.
- Use the same `shared-key` for clippy and tests on one system. Budget about 1.5 GB for each of the three systems.
- sccache 0.23.0 with the GitHub cache backend helps when many jobs build the same crates with the same flags. It cannot cache linking or proc macros, and the upload limit of 200 entries a minute applies. Start without it.

### 7.5 Linkers

| System | Choice | Reason |
|---|---|---|
| Linux x64 | Rust default | rust-lld is the default on `x86_64-unknown-linux-gnu` since 1.90 (https://blog.rust-lang.org/2025/09/18/Rust-1.90.0/) |
| Linux ARM64 | `-fuse-ld=lld` | Zed sets it for this target. mold 3.1.0 is the faster alternative |
| Windows | `linker = "rust-lld"` in CI and locally, tested once against `link.exe` | Faster and lower memory use (unverified figure). Use `link.exe` for releases if debug files or signing misbehave |
| macOS | Apple's linker | Already fast |

wild 0.11.0 is promising and too young for releases.

Use `+crt-static` on Windows, as Zed does, so that the app does not need the Visual C++ runtime. libmpv is a separate DLL with its own runtime, which is safe as long as no memory is freed across the border.

### 7.6 Native libraries

The main build should need no C toolchain beyond `cc`. Open libmpv with `libloading` at run time. Then `cargo check`, clippy and most tests run without it on every system.

| Library | Windows | macOS | Linux |
|---|---|---|---|
| libmpv for development | zhongfly `mpv-dev-lgpl` archive, x64 and ARM64, fixed date and SHA-256 | Homebrew, for local tests only | Distro package |
| libmpv for release | Own `media-libs.yml` build, cross compiled on Linux with the mpv-winbuild scripts | Own Meson build, arm64 | Own Meson build in the 22.04 container |
| dav1d | Inside FFmpeg. For stills use a pure Rust AVIF path first (02) | same | same |
| libheif | vcpkg port, 1.23.7. Only if the pure Rust HEIC decoder fails its tests | same | same |

vcpkg has ports for FFmpeg 9.1, dav1d, libheif and libde265. No `mpv` port was found at the expected path, so vcpkg does not solve libmpv.

Publish the results as assets of a separate tag such as `media-libs-2026.12.1`, and list them in a checked in `native/lock.toml` with URL, size and SHA-256. An `xtask fetch-native` command downloads and verifies them. Release tags of the app then never rebuild FFmpeg, and a security fix in FFmpeg needs one library build and one small app release.

### 7.7 Release tools compared

| Tool | Produces | Verdict |
|---|---|---|
| dist (cargo-dist 0.34.0, 2026-11-02) | Archives, shell and PowerShell installers, npm, Homebrew formula, MSI. Attestations and Azure signing | Made for command line tools. No dmg, AppImage or deb |
| cargo-packager 0.11.8, 2025-11-27 | dmg, app, deb, AppImage, pacman, NSIS, MSI | Closest match. No release for 13 months, though the repository is active |
| cargo-bundle 0.12.0, 2026-09-20 | app, deb and others | oculante uses it for macOS only |
| goreleaser | Many, with signing | Rio uses the paid Pro edition for its split builds |
| Own scripts | Anything | Zed, WezTerm and Alacritty do this |

Write our own: one Inno Setup script, one macOS shell script, one AppImage script, each runnable by hand. Bundling, signing order and the separate media library are the hard parts, and no tool handles them for us. Use cargo-packager to compare results if a script gets stuck.

### 7.8 Artifacts, nightlies and trust

- Artifacts in public repositories are kept up to 90 days (https://docs.github.com/en/organizations/managing-organization-settings/configuring-the-retention-period-for-github-actions-artifacts-and-logs-in-your-organization). The limits page gives a free account 500 MB of artifact storage, and whether that applies to public repositories is unverified. Set `retention-days: 3` for pull requests and 7 for `main`.
- Publish nightlies as dated pre-releases, for example `nightly-2026-12-27`, and delete those older than 14 days.
- Turn on immutable releases. Assets and tags cannot change after publishing, and GitHub creates an attestation. Upload all files to a draft first (https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases). A rolling `nightly` tag conflicts with this, which is another reason for dated names.
- Add `actions/attest` so that users can run `gh attestation verify file --repo udaysinh-git/FastMedia` (https://docs.github.com/en/actions/concepts/security/artifact-attestations).
- Pin third party actions by commit hash, set `permissions: contents: read` at the top, and give write access only to the publishing job.
- Keep signing secrets in a protected environment `release`, limited to `v*` tags. Never build pull request code in a `pull_request_target` workflow.

## 8. Working on a 16 GB Windows machine

Reasonable locally: `cargo fmt`, `cargo check`, clippy on one crate, unit tests of small crates, and running builds downloaded from CI. Leave release builds, LTO, libmpv and full test runs to CI.

```toml
# %USERPROFILE%\.cargo\config.toml, or .cargo\config.toml outside version control
[build]
jobs = 4
target-dir = "F:/cargo-target/fastmedia"

[profile.dev]
debug = "line-tables-only"

[profile.dev.package."*"]
debug = false
opt-level = 2
```

- `jobs` caps parallel compilers, which is what limits peak memory. Lower it to 2 if the machine swaps.
- `opt-level = 2` for dependencies makes decoders usable in a debug run. It costs one long first build and nothing for `cargo check`.
- A shared target folder helps when several checkouts of the same project exist. Parallel commands on it wait for each other. Point rust-analyzer at its own folder with `rust-analyzer.cargo.targetDir`, and accept the extra disk space.
- `build.build-dir` is stable now and separates intermediate files from final ones (https://doc.rust-lang.org/stable/cargo/reference/config.html#buildbuild-dir).
- Skip the Cranelift backend. It needs nightly, exists for x86_64 Windows, does not support unwinding on Windows, and only partly supports `std::arch` SIMD (https://github.com/rust-lang/rustc_codegen_cranelift). Our decoders use SIMD, and `catch_unwind` guards them.
- Split the workspace into small crates (`fm-core`, `fm-decode`, `fm-remote`, `fm-media`, `fm-ui`, `fm-app`), so a check of one crate does not touch the GPU stack.
- Exclude the target folder from Defender scanning if the owner agrees. It is a security setting, so it stays the owner's choice.

CI from the command line:

```sh
gh pr create --fill
gh pr checks --watch                              # wait for the current pull request
gh pr edit --add-label build                      # ask for installers on this pull request
gh workflow run package.yml --ref my-branch -f os=windows
gh run list --workflow package.yml --limit 5
gh run watch <run-id> --exit-status
gh run view <run-id> --log-failed                 # only the failing steps
gh run rerun <run-id> --failed
gh run download <run-id> -n fastmedia-windows-x64 -D F:/tmp/fm
```

## 9. Untrusted files

### 9.1 History

| Case | What happened |
|---|---|
| Apple ImageIO, CVE-2025-43300 | Out-of-bounds write from an image file, used in targeted attacks, fixed August 2025 (https://www.helpnetsecurity.com/2025/08/20/apple-zero-day-vulnerability-exploited-in-extremely-sophisticated-attack-cve-2025-43300/) |
| FFmpeg MagicYUV, CVE-2026-8461 | Heap write from an AVI, MKV or MOV. It crashed mpv, Kodi and ffmpegthumbnailer. Code execution was shown with ASLR off. Fixed in 8.1.2, June 2026 (https://jfrog.com/blog/pixelsmash-critical-ffmpeg-vulnerability-turns-media-files-into-weapons/) |
| libheif and libde265 | A run of advisories in autumn 2026, including heap overflow and use after free (https://github.com/strukturag/libheif/security/advisories, https://www.openwall.com/lists/oss-security/2026/09/18/17) |
| Windows Imaging Component, CVE-2025-50165 | JPG handling flaw analysed by ESET, in the encoding path (https://www.eset.com/us/about/newsroom/research/eset-research-analyzed-a-critical-flaw-in-windows-imaging-component-which-abuses-jpg-files/) |
| libwebp, CVE-2023-4863 | Heap overflow exploited through browsers in 2023 (unverified here, widely reported) |

Two conclusions. The serious bugs are in C and C++ decoders, so 02's preference for Rust decoders is the most effective protection. OS decoders are no safer by nature, so a HEIC decoded through ImageIO or WIC also belongs in the worker. Remote places and automatic thumbnails raise the risk, because a file is decoded without being opened.

### 9.2 What others do

| Program | Method |
|---|---|
| Chromium | Rule of 2: of untrusted input, unsafe language and high privilege, allow at most two (https://chromium.googlesource.com/chromium/src/+/HEAD/docs/security/rule-of-2.md). JPEG XL uses the Rust decoder for this reason (https://developer.chrome.com/blog/jpeg-xl-in-chrome). On Windows the sandbox combines a restricted token, a job object, a hidden desktop, untrusted integrity and optionally an AppContainer (https://chromium.googlesource.com/chromium/src/+/main/docs/design/sandbox.md) |
| Firefox | Media decoders run in a separate sandboxed process (https://source.firefox.dev/docs/dom/ipc/process_model.html) |
| Loupe with glycin 4 | One process per loader, reused, ended after 30 idle seconds. bubblewrap, seccomp allow list, memory limit by `setrlimit`, file data over a socket, pixels back through a sealed memfd (https://gitlab.gnome.org/GNOME/glycin). Sandboxing works on Linux only. On other systems the decoders run inside the app |
| Quick Look | Extensions run in their own sandbox (unverified detail) |
| Windows Explorer | Thumbnail handlers in an isolated process, preview handlers at low integrity (links in 3.3) |

Loupe is the closest relative, and 01 records complaints about its start time next to Eye of GNOME. No published figure separates the cost of its sandbox.

### 9.3 Cost for a fast viewer

Estimates, all unverified and to be measured on the reference machine:

| Step | Estimate |
|---|---|
| Start a small worker process | 1 to 5 ms on Linux, 5 to 15 ms on macOS, 10 to 30 ms on Windows, more with antivirus scanning |
| Send a request to a running worker | Well under 1 ms |
| Return 96 MB of pixels through shared memory | No copy. The upload to the GPU is needed in any case |
| Memory of an idle worker | 5 to 15 MB if it does not load the UI crates |

A warm worker costs almost nothing. Only the first file in a cold start would pay for the process. So the first JPEG should never wait for it.

### 9.4 Design

1. Define a `Decoder` interface that takes a readable handle or bytes plus limits, and returns pixels in a shared memory buffer. The caller cannot tell whether it ran in the app or in the worker.
2. Decode JPEG, PNG, WebP, GIF, BMP, TIFF, QOI and other pure Rust formats in the app, on a thread, under `catch_unwind` with limits. This needs `panic = "unwind"` in release builds.
3. Run anything that touches C, C++ or OS decoders in the worker: libheif, LibRaw, ufbx, OS HEIC, extraction of 7z and RAR. Also run background thumbnails there for remote folders.
4. Start the worker after the first frame is on screen, keep one alive, and let two run while thumbnails are made. Replace a worker after a crash, a time limit or 500 files. Remember a file that crashed it and show "cannot open".
5. Use the same executable with a hidden `--worker` argument, or a second small program. A second program starts faster and loads fewer libraries. Prefer it.
6. Move the pure Rust formats into the worker as well once measurements show no loss for next and previous.

The app opens the file and passes a handle or streams bytes. The worker then needs no access to files or network.

| System | Restriction | Admin rights | Notes |
|---|---|---|---|
| Windows | AppContainer without capabilities, plus a job object with one process, `ProcessMemoryLimit` and kill on close, plus mitigation policies (no child processes, no dynamic code) | None | AppContainer blocks network, files and windows of others (https://learn.microsoft.com/en-us/windows/win32/secauthz/appcontainer-isolation). The folder with the worker program must be readable for app packages, which matters for the portable build. `rappct` 0.13.3 is a young wrapper. A few hundred lines on the `windows` crate are an alternative |
| Linux | `no_new_privs`, Landlock with no file access, seccomp allow list, `RLIMIT_AS`, `RLIMIT_CPU` | None | `landlock` 0.4.8 (kernel 5.13 or newer) and `seccompiler` 0.5.0. No user namespaces needed. Ubuntu since 23.10 restricts those through AppArmor, so bubblewrap can fail from an AppImage (https://discourse.ubuntu.com/t/understanding-apparmor-user-namespace-restriction/58007). Inside Flatpak the same calls add to the existing sandbox |
| macOS | Helper with the App Sandbox entitlement and no others, as an XPC service or plain helper | None | `sandbox_init` is deprecated and custom profiles are unsupported by Apple (https://developer.apple.com/forums/thread/747880). Each XPC service has its own sandbox. No equivalent of a hard memory limit was confirmed, so the app must watch and kill |

If a restriction cannot be applied, for example on an old kernel, run without it and note that on the diagnostics page.

Video is the larger problem. libmpv in the main process means any FFmpeg bug runs with the user's rights. 02 already plans to share frames through a D3D11 shared handle, a DMA-BUF or an IOSurface. All three can cross process borders, so libmpv can run in a "media" process and hand over textures. It also protects the app from GPU driver crashes. The price is a control channel in place of direct calls, more work for audio device and media key handling, and weaker limits, because the process needs the GPU and audio. Do the first milestone in process behind the `VideoBackend` trait, keep that trait free of raw pointers, and move libmpv out before remote places are enabled by default. On its own this gives crash safety. A tight sandbox around it is a later step.

Until then: build FFmpeg with only the decoders and demuxers we want, pass `--no-config`, `ytdl=no` and `load-scripts=no` to mpv, limit its protocols to files and our own stream callback, and do not make automatic video thumbnails on remote places.

### 9.5 Decompression bombs

- Read the header first. Refuse or tile when width times height times bytes per pixel exceeds the limit. Do the multiplication in `u64` with checked arithmetic.
- `image` has `Limits` with maximum width, height and allocation. Width and height have no default limit, and only those two are documented as strict (https://docs.rs/image/latest/image/struct.Limits.html). Set all three.
- Suggested caps: 512 MB per decoded image in the app, or a quarter of free memory if lower. Larger files go to the tiled path or the "Load anyway" button in the UI spec. 64 MB for a thumbnail job.
- SVG: resvg in the worker or with a node limit, a pixel limit and no external files. 01 notes a viewer that used 39 GB on a 19 MB SVG.
- Archives: limit the unpacked total, the ratio, the entry count and nesting. Reject absolute paths and `..` in names.
- 3D: check vertex and index counts against the file size before allocating. glTF may reference external files: allow only paths under the model's own folder, never URLs.
- Time limits: 10 s for an opened file, 2 s for a thumbnail.

### 9.6 Fuzzing

- cargo-fuzz 0.13.2 needs nightly and does not run on Windows (https://github.com/rust-fuzz/cargo-fuzz). Run it in the nightly workflow on Linux, 20 to 30 minutes over all targets, with the corpus in the cache.
- Fuzz our own parsers first: MPO, `.splat`, SPZ, MPF, listing parsers for copyparty and WebDAV, the worker protocol and the zip reader. image-rs and mpv are already in OSS-Fuzz (https://github.com/google/oss-fuzz/tree/master/projects).
- Keep every crashing file as a regression test. Run the whole test corpus through the worker in normal CI.
- Follow FFmpeg, mpv, dav1d and libheif releases through the weekly job. For a fixed remote bug, aim to publish within a few days. The separate library tag in 7.6 makes this cheap.

Add a `SECURITY.md` with GitHub private vulnerability reporting before the first release.

## 10. App basics

### 10.1 File locations

`directories` 6.0.0 (January 2025) follows each system's rules and is stable. `etcetera` 0.11.0 is the alternative when macOS should use XDG style folders.

| Kind | Windows | macOS | Linux |
|---|---|---|---|
| Settings, keys | `%APPDATA%\FastMedia\config` | `~/Library/Application Support/FastMedia` | `~/.config/fastmedia` |
| Database, history | `%LOCALAPPDATA%\FastMedia\data` | same folder as settings | `~/.local/share/fastmedia` |
| Thumbnails, remote cache | `%LOCALAPPDATA%\FastMedia\cache` | `~/Library/Caches/FastMedia` | `~/.cache/fastmedia` |
| Logs, crash files | `%LOCALAPPDATA%\FastMedia\logs` | `~/Library/Logs/FastMedia` | `~/.local/state/fastmedia` |

Put these choices in one module with an override: `--data-dir`, then `FASTMEDIA_DATA_DIR`, then portable mode, then the system folder. The crate's own naming differs slightly, so fix the paths in tests.

### 10.2 Portable mode

The app is portable when a folder `data` exists beside the program. The zip contains that folder, the installer does not. If the folder is not writable, say so once and use the system folder. In portable mode nothing goes to the registry. Passwords live in the OS store and do not travel with the folder, so offer a passphrase protected file as in 03. On Linux the same rule applies next to the AppImage file.

### 10.3 Logs and crashes

- `tracing` with `tracing-appender` 0.2.6, daily files, 5 files kept, level `info`. Record timings and formats. File names and server addresses only at `debug` level.
- Set up logging after the first frame, or write to a memory buffer first, so that start time is not spent on it.
- A panic hook writes version, OS, GPU, message and backtrace to a text file. Panics caught in a decode thread are logged and shown as a file error.
- Native crashes in libmpv or a driver bypass the panic hook. `crash-handler` 0.8.1 and `minidumper` 0.11.0 write a minidump from a second process, which is the reliable way (https://github.com/EmbarkStudios/crash-handling). The worker process can take that role. Add this in v1.
- On the next start show one notice: "FastMedia closed unexpectedly", with "Show report" and "Report on GitHub". The second opens a prefilled issue with the text only. Say that a minidump may contain parts of open files, and never attach it automatically.
- Store debug symbols (PDB, dSYM, `.debug`) as release assets, or minidumps are unreadable.

### 10.4 Translations

| | Fluent | `rust-i18n` 4.2.4 |
|---|---|---|
| Crates | `fluent-bundle` 0.16.0, `i18n-embed` 0.16.0 | One |
| Plurals, gender, word order | In the language files | Limited (unverified for version 4) |
| Last release | May and July 2025 | September 2026 |
| Missing key check | Through `i18n-embed-fl` at compile time | At run time |

Choose Fluent. Strings such as `3 selected` and `4 new items` need plural rules, and the format has been stable for years. Load only the active language and English. Get the language from `sys-locale` 0.3.2. Weblate offers free hosting for open source projects (unverified terms).

### 10.5 Settings file

- `settings.toml` and `keys.toml`, as in the UI spec. First key: `version = 1`.
- Read into structs with `#[serde(default)]`, so missing keys are fine. Keep unknown keys when writing, so that an older version does not delete newer settings. `toml_edit` keeps comments and order.
- Migrations are small functions from version n to n+1 on the TOML tree. Save `settings.v1.bak` first. Keep one test file per released version.
- Write to a temporary file, flush, then rename. On a parse error keep the running values, show the line number, and never overwrite the user's file.
- Publish a JSON schema made with `schemars`, so that editors can complete it.
- The SQLite database uses `PRAGMA user_version` and the same step by step approach.

## 11. Accessibility

AccessKit 0.25.2 (October 2026) has released adapters for Windows (UI Automation), macOS (NSAccessibility) and Unix (AT-SPI over D-Bus), at rough parity with each other. Rich text is still missing (https://github.com/AccessKit/accesskit). This is enough for buttons, lists, sliders, images and simple text fields, which covers the UI spec.

| Toolkit | AccessKit state, 2026-12-27 |
|---|---|
| egui 0.38.1 | Integrated, on by default in eframe (https://github.com/emilk/egui) |
| Slint 1.19.1 | Used by its winit backend. Its licence is GPL-3.0, a royalty free licence with conditions, or paid, which needs care next to section 2 |
| Masonry and Xilem 0.5.0 | Integrated in the core |
| GPUI 0.3.0 | Integrated on Windows, macOS and Linux. Merged during 2026, with focus fixes still open (https://github.com/zed-industries/zed/pull/66631) |
| Blitz (Dioxus) | Integrated |
| iced 0.14.0 | Not merged. Two draft pull requests are open, #3111 and #1849 (https://github.com/iced-rs/iced/pull/3111) |
| Plain winit | `accesskit_winit` 0.34.3 |

Integration means the hooks exist. Quality per widget has to be tested with NVDA, VoiceOver and Orca. The virtual grid needs total count and position on its nodes. Requirements for the toolkit study: custom nodes for the canvas, live announcements, and tree building only when a screen reader is active, so that it costs nothing otherwise.

A CI test can read the AccessKit tree without a screen reader and fail on controls that have no name.

## 12. Order of work

1. Before the first code: licence files, `deny.toml`, `ci.yml`, `SECURITY.md`, folder layout, path module.
2. With the first window: single instance, manifest, first frame timing, `package.yml` with zip and AppImage, smoke test.
3. With video: `media-libs.yml`, `native/lock.toml`, source archive, notices.
4. Release 0.1: Inno Setup, per user associations, attestations, immutable release, unsigned. Then the SignPath application, winget and Scoop.
5. Before remote places: worker process with restrictions, thumbnail limits, libmpv in its own process.
6. macOS public release: Developer ID, notarised dmg, Sparkle, cask when the star count allows it.
7. v1: Flathub, Store MSIX, updater, minidumps, translations.

## 13. Decisions needed

1. Licence: `MIT OR Apache-2.0` as recommended, or GPL-3.0-or-later.
2. HEVC and VVC: everything in the default download, or the split in option C of section 2.5.
3. Whether macOS is a public target for 0.1, which means 99 USD a year.
4. Whether the owner accepts the public display of a legal name on a Certum certificate if SignPath declines, and an identity check for the Store.
5. The app ID. It is hard to change after Flathub, the Store and macOS use it.
6. Whether libmpv must run in its own process for the first release with remote places.
7. Who writes and submits the Flathub manifest, given its submission policy.

## 14. Not verified

- All timings in 9.3, and any speed gain from linkers or caches for this project.
- Whether the LGPL libmpv build works on macOS with the wanted options, and its build time there.
- GitHub artifact storage limits for public repositories.
- Whether SignPath accepts self-built libmpv as our own binary.
- Certum signing from a GitHub runner without manual login.
- HEVC, H.264, AAC and Dolby terms for a free program, beyond the pages quoted.
- Store policy on full trust MSIX apps that download an extra codec library.
- Signing needs of Quick Look extensions in ad hoc builds.
- Behaviour of the user namespace restriction in Ubuntu 26.04.
- Screen reader quality in any of the toolkits listed.
