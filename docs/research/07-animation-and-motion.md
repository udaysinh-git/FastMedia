# Animation and motion

Research date: 2026-12-27. Versions, dates and star counts were read from crates.io and the GitHub API on that day. Nothing here was built or measured by this project.

How to read this file:

- "Unverified" means no source was found, or the claim rests on general knowledge.
- "Proposal" marks a decision made here. All durations and spring values for FastMedia are proposals to be tuned on real hardware.
- Toolkit claims come from source code, documentation and issue trackers. No toolkit was run.

## 1. Main findings

1. The morph should be one textured, rounded rectangle drawn by FastMedia's own wgpu code in a layer above both screens. The grid hides its cell, the overlay flies the picture, and the viewer takes over when it lands. Flutter, Compose and the web's View Transitions all use this overlay design (section 3).
2. FastMedia has an easy case. Its grid shows whole, uncropped frames, so the thumbnail and the fitted picture have the same aspect ratio. The usual morph needs no crop animation and no stretch.
3. The viewer becomes the active screen on the first frame of the morph. Keys, wheel and clicks go to it at once. Pressing next during an opening morph lands it immediately and shows the next picture.
4. Next and previous stay cuts. GNOME's viewer Loupe added a slide there, and users asked for it to go because it slows comparison and makes some of them feel sick ([#245](https://gitlab.gnome.org/GNOME/loupe/-/issues/245), [#303](https://gitlab.gnome.org/GNOME/loupe/-/issues/303)).
5. Write a small animation engine in the project. The mathematics is under 150 lines, and the most used crate in this area, `lilt`, has no velocity in its model. GPUI's `spring.rs` is a good Apache-2.0 reference.
6. Starting values: open with response 0.28 s and damping ratio 1.0, close with 0.24 s and 1.0, and release after a drag with 0.30 s and 0.85. Opening passes 90% of the way in about 175 ms.
7. egui, iced, Slint and a custom wgpu layer can host the morph for every media type today. GPUI can morph still images but cannot show an external GPU texture on Windows or Linux yet, which blocks video and 3D. Freya is the only toolkit found with a ready-made shared element component (`Portal`), and it has the same texture gap.
8. The hard part is frame delivery. winit still has no frame pacing API, wgpu 31 has a swapchain regression on resize, and macOS lowers its refresh rate when frames are skipped (section 6).

## 2. What makes the reference experiences feel good

### Apple: the source of most of the rules

"Designing Fluid Interfaces" (WWDC 2018, https://developer.apple.com/videos/play/wwdc2018/803/) gives rules that apply here directly:

- Respond at once, and allow constant redirection and interruption.
- Describe a spring with two values: damping (how much it overshoots) and response (how fast it approaches the target). Stiffness, mass and damping force stay internal.
- Start with 100% damping, which has no overshoot. Their example: a tap that opens Now Playing uses 100% because a tap has no momentum. A swipe that dismisses it uses 80%, because the gesture has momentum.
- Keep content attached one to one to the finger. Use the recent history of the movement to get the release velocity, and ignore the bare last position.
- Decide where a thrown object goes from its projected end position, using the velocity and the scroll deceleration rate.
- Soften limits with a rubber band.

"Animate with springs" (WWDC 2023, https://developer.apple.com/videos/play/wwdc2023/10158/) explains why springs suit this better than fixed curves. A spring can start with any velocity, so a retargeted animation has no jump in speed. It also separates perceptual duration from settling duration and advises against making the app wait for settling.

Default values in SwiftUI:

| Preset | Values | Source |
| --- | --- | --- |
| `spring` | response 0.5, damping 0.825 | https://developer.apple.com/documentation/swiftui/animation/spring(response:dampingfraction:blendduration:) |
| `interactiveSpring` | response 0.15, damping 0.86 | https://developer.apple.com/documentation/swiftui/animation/interactivespring(response:dampingfraction:blendduration:) |
| `snappy` | duration 0.5, bounce 0.15 | https://developer.apple.com/documentation/swiftui/animation/snappy(duration:extrabounce:) |

These are phone values. A desktop viewer opened hundreds of times a day needs shorter ones.

### iOS zoom transition and Photos

iOS 18 made the Photos style zoom available to all apps (WWDC 2024, https://developer.apple.com/videos/play/wwdc2024/10145/). Points worth copying:

- The tapped cell morphs into the new screen, and the user can grab and drag it from the beginning or during the transition.
- The source is found through a stable identifier, and the lookup runs again on the way out, because the source view may have changed.
- An interrupted push is never cancelled. The system converts it into a pop, so the opened screen always goes through its full life cycle. FastMedia should copy this: opening commits immediately, and an early close is a normal close that starts from the current position.

Exact values used by Photos for scale, background fade and release threshold are not published. They are unverified, and the numbers in section 9 are proposals.

### macOS Quick Look

The Quick Look panel asks the calling app for the item's rectangle on screen and for a transition image, then zooms between them. If the app returns an empty rectangle the panel fades instead ([source frame](https://developer.apple.com/documentation/quicklookui/qlpreviewpaneldelegate/previewpanel(_:sourceframeonscreenfor:)), [transition image](https://developer.apple.com/documentation/quicklookui/qlpreviewpaneldelegate/previewpanel(_:transitionimagefor:contentrect:))). The image call also returns a content rectangle, because an icon's picture is smaller than the icon. This is a small and complete contract, and section 8 uses the same one.

### Android

- Material's container transform ([source](https://github.com/material-components/material-components-android/blob/master/lib/java/com/google/android/material/transition/MaterialContainerTransform.java)) runs fade, scale and shape over different parts of the progress. On enter the fade takes 0 to 0.25 and the shape 0 to 0.75. On return the fade takes 0.60 to 0.90 and the shape 0.30 to 0.90. The scrim is black at 32%.
- Material's current motion system uses springs ([documentation](https://github.com/material-components/material-components-android/blob/master/docs/theming/Motion.md)). Movement and effects (colour, opacity) have separate springs. Movement uses damping 0.9 with stiffness 1400, 700 or 300 for small, partial and full screen. Effects use damping 1 with 3800, 1600 and 800. With mass 1 the movement springs equal responses of 0.17, 0.24 and 0.36 s.
- Compose draws the shared element in an overlay above other content and offers two resize modes: scale the finished layout, or lay out again on every frame ([documentation](https://developer.android.com/develop/ui/compose/animation/shared-elements/customize)). For media, scaling is the right one.
- Telegram for Android runs its photo viewer open and close animations in 200 ms ([PhotoViewer.java](https://github.com/DrKLO/Telegram/blob/master/TMessagesProj/src/main/java/org/telegram/ui/PhotoViewer.java)).

### The web

- View Transitions capture the old state, build a layer above the page, animate each named group's transform and size, and cross fade the two images. The default length is 0.25 s. Blending uses `plus-lighter` so identical pixels do not dim in the middle of the fade ([specification](https://drafts.csswg.org/css-view-transitions-1/)). The old image is a static snapshot, and pointer input goes to the document root while rendering is suppressed. The snapshot model is weaker than what FastMedia needs, because it cannot be grabbed.
- FLIP means: record the first rectangle, apply the final layout, transform back to the first, then play. The article points to a window of about 100 ms after input in which preparation goes unnoticed (https://aerotwist.com/blog/flip-your-animations/).
- Motion's `layoutId` links two elements and corrects corner radius and shadow, which would otherwise stretch with the scale. For images whose aspect ratio changes, its documentation suggests animating position only (https://motion.dev/docs/react-layout-animations). FastMedia draws the rectangle in a shader at its true size, so it has no stretch to correct.
- Flutter's Hero moves the element into an overlay, leaves its place in the source empty, and returns it at the end (https://docs.flutter.dev/ui/animations/hero-animations).

### Fast desktop programs

- Raycast opens with no animation, and Emil Kowalski, who also describes his work at Linear, recommends never animating keyboard actions repeated hundreds of times a day. He keeps interface animations under 300 ms and prefers interruptible ones (https://emilkowal.ski/ui/you-dont-need-animations, https://emilkowal.ski/ui/great-animations).
- Zed kept interface motion rare for a long time. Its framework gained springs in August 2026 ([PR 62778](https://github.com/zed-industries/zed/pull/62778)), and the editor's optional cursor movement uses a critically damped spring ([PR 50572](https://github.com/zed-industries/zed/pull/50572)).
- Telegram Desktop fades its media viewer controls in over 200 ms and out over 600 ms after a wait of 1100 ms ([media_view.style](https://github.com/telegramdesktop/tdesktop/blob/dev/Telegram/SourceFiles/media/view/media_view.style)). It animates geometry changes inside the viewer. No thumbnail to viewer morph was found in the part of the code that was searched.
- Arc and Linear publish no values. How their apps behave is unverified.

### Values that recur

| Property | Common practice |
| --- | --- |
| Open | 250 to 300 ms, or a spring with response 0.24 to 0.36 |
| Close | The same or shorter |
| Overshoot | None after a click, slight after a throw |
| Backdrop | Dims with the progress of the movement |
| Content change | Cross fade early on open, late on close |
| Radius and shadow | Follow progress and are computed at the current size |

## 3. Mechanics of a media morph

### Geometry

Use three springs with equal parameters: centre x, centre y and width. Height comes from the picture's aspect ratio. With equal parameters every edge moves along a straight line, and a new target changes only the three target numbers.

Take the aspect ratio from the file's real dimensions after orientation is applied. A 160 x 107 thumbnail of a 6000 x 4000 picture is off by a fraction of a pixel, which becomes several pixels at full size and shows as a jump at landing.

The picture may be scaled by a factor of 10 or more. Interpolating width linearly makes the start look fast in relative terms. Interpolating the logarithm of the width gives an even zoom, but the edges then move along curves. Start with linear width and compare both in the prototype.

Snap the final rectangle to physical pixels before the spring starts, so the last frame of the flight equals the first resting frame. Do not snap during flight.

### Crop

A crop is needed only in these cases:

- The default fit mode is "Fill the window". The target rectangle is the canvas, and the texture coordinates animate from the whole picture to the visible part.
- The source is a frame in the filmstrip whose width was clamped, or a cover.
- The source is a folder picture inside the folder shape.

Treat the crop as a second rectangle in texture space and interpolate both rectangles with the same progress. The rectangle on screen must always have the aspect ratio of the crop rectangle.

### Corner radius

Grid thumbnails and media both have radius 0 in the spec, so the radius stays 0 for pictures. Album covers have 2 px. A radius during flight would remove and then restore corners of the user's picture. The shader should support a radius anyway, for covers, for dragging, and in case the design changes.

A signed distance function gives an antialiased rounded rectangle at any size with one evaluation per pixel:

```
q = abs(p - centre) - half_size + radius
d = length(max(q, 0)) + min(max(q.x, q.y), 0) - radius
alpha = clamp(0.5 - d / pixel_width, 0, 1)
```

### Changing resolution in flight

1. Frame 1 draws the thumbnail texture that is already on the GPU. It costs nothing to prepare, so the click is answered on the next frame.
2. Decoding starts on pointer press, or earlier for the selected item. It targets the display size first.
3. When the larger texture is resident, blend from the old to the new over 80 ms inside the same rectangle.
4. After landing, further upgrades follow the spec: swap with no fade and no change of position.

Compute the blend as `mix(old, new, t)` in one shader pass, in linear light, with premultiplied alpha. Drawing two half transparent quads on top of each other would let the background show through in the middle. Both textures must have the same colour conversion applied, because a colour shift shows more than a change in sharpness. Generate thumbnails in a known colour space with the source profile applied.

If the full picture never arrives during the flight, the enlarged thumbnail lands and stays, as the spec already allows. The morph must never wait for a decode. The spec's target of a full 24 megapixel decode in 200 ms fits within the visible part of the flight.

### Video

- Open the decoder at the click. The thumbnail is the poster and flies at once.
- When the first frame is on the GPU, blend from poster to video over 80 ms. Playback and sound start then, even in mid flight. Each display frame samples the newest video frame.
- Give the video renderer its final output size once. Changing the size on every frame would reallocate textures. The overlay scales the finished frame.
- The thumbnail often shows a different moment from the first frame, so the blend here is a real cross fade. If playback resumes at 12:04, a stored picture of that moment would be the better poster.
- On close, pause, keep the last frame, fly it back, and blend to the thumbnail between 60% and 90% of the way.
- Controls appear after landing, and on pointer movement as usual. They are never part of the flight.

### 3D

- Render 3D thumbnails with the viewer's default camera, light and framing: 35 degrees round, 20 degrees up, sphere filling 80% of the shorter side. The square thumbnail then matches the central square of the viewport.
- Fly the thumbnail to that central square. The area outside is canvas colour and has nothing to reveal.
- When the model is loaded, blend from the thumbnail to the live view. Render the live view to a texture of its final size.
- If the pointer starts an orbit in flight, land at once and orbit.
- On close, use the current view as the flying picture and blend it to the thumbnail late, since the user has probably turned the model. Do not turn the camera back.
- Compile 3D pipelines when idle after start. A pipeline compiled during the morph would drop frames. wgpu has an open request for [asynchronous pipeline creation](https://github.com/gfx-rs/wgpu/issues/10438).

### Audio

The grid cover flies to the cover position in the audio view. Text and waveform appear with the scrim. There is no blend unless a larger cover exists.

### The source cell

- While an item is in flight or open, its cell draws an empty space of the same size. The name stays.
- The selection outline is drawn at the resting place only, so it returns when the picture lands.
- After next or previous in the viewer, the hidden cell is the one for the current item.
- At landing, the overlay stops drawing and the cell starts drawing in the same frame, with the same texture and the same snapped rectangle.

### When the source is out of view

The spec selects the last viewed item on return and scrolls to it if it is off screen. Do that scroll instantly, before the first frame of the close, while the picture still covers the grid. A partly visible cell is also scrolled fully into view, so the flight never ends under the header.

Some cases have no target rectangle: the file was opened from the OS, a filter hides the item, or the listing has not loaded. Then the picture shrinks to 94% and fades over 120 ms. List view does have a target, its 24 px thumbnail.

### Closing and dragging

A drag controls position, scale and scrim directly. On release, pass the pointer velocity to the springs and pick the target:

- Projected distance = velocity * d / (1 - d) / 1000, with velocity in px/s and d = 0.998. A release at 800 px/s adds about 400 px. The formula is shown in the talk above, and a [community project](https://github.com/nathangitter/fluid-interfaces) has it as code.
- Close when the projected downward distance exceeds 15% of the window height. Otherwise spring back to the fitted position.
- Dragging against the closing direction uses a rubber band: `offset = (1 - 1 / (x * 0.55 / h + 1)) * h`. The 0.55 is a widely quoted value for iOS and is unverified.

## 4. Animation engine and Rust crates

### Spring mathematics

With response `r` and damping ratio `z`, natural frequency is `w = 2 * pi / r`, stiffness is `w * w` and damping force is `2 * z * w` for mass 1. Slint documents the same model, with damping ratio = 1 - bounce ([reference](https://docs.slint.dev/latest/docs/slint/reference/language/animations/)).

For critical damping, with displacement `x` from the target and velocity `v`:

```
e  = exp(-w * dt)
b  = v + w * x
x' = (x + b * dt) * e
v' = (v - w * b * dt) * e
```

This is exact for any time step. Semi implicit Euler integration is a few operations cheaper, but the result depends on frame rate, and it can become unstable when a frame is long compared with the stiffness. A flight has three or four springs, so the saving has no value. Use the exact form.

Time for a critically damped spring to cover a share of the distance from rest, computed from the formula:

| Response | Stiffness | 50% | 90% | 95% | 99% |
| --- | --- | --- | --- | --- | --- |
| 0.12 s | 2742 | 32 ms | 74 ms | 91 ms | 127 ms |
| 0.18 s | 1218 | 48 ms | 111 ms | 136 ms | 190 ms |
| 0.22 s | 816 | 59 ms | 136 ms | 166 ms | 232 ms |
| 0.24 s | 685 | 64 ms | 149 ms | 181 ms | 254 ms |
| 0.28 s | 504 | 75 ms | 173 ms | 211 ms | 296 ms |
| 0.36 s | 305 | 96 ms | 223 ms | 272 ms | 380 ms |
| 0.50 s | 158 | 134 ms | 310 ms | 378 ms | 528 ms |

A damping ratio of 0.85 overshoots by 0.6% from rest, and 0.8 by 1.5%. A throw adds more, depending on its velocity.

### Crates

| Crate | Version, date | State | Fit |
| --- | --- | --- | --- |
| [`lilt`](https://github.com/cyypherus/lilt) | 0.8.2, 2026-07-28 | Maintained. iced uses it. | Eased transitions as a function of time. Can be interrupted from the current value. No velocity was found in its source. |
| [`animato`](https://github.com/AarambhDevHub/animato) | 1.7.4, 2026-11-22 | Active, 67 stars, very wide scope | Springs, timelines, paths. Too much for this need. |
| [`simple-easing`](https://github.com/chpio/simple-easing) | 1.1.2, 2026-11-16 | Maintained, small | Standard easing curves only |
| [`keyframe`](https://github.com/HannesMann/keyframe) | 1.1.1, 2022-07-11 | No release in four years | Curves and sequences |
| [`interpolation`](https://github.com/pistondevelopers/interpolation) | 0.3.0, 2023-08-26 | Stable, quiet | Lerp and easing traits |
| [`mina`](https://github.com/focustense/mina) | 0.1.1, 2023-06-15 | Quiet since 2023 | Style animation by state |
| [`anim`](https://github.com/Joylei/anim-rs) | 0.1.4, 2021-12-31 | Inactive | Timelines |
| [`cosmic-time`](https://github.com/pop-os/cosmic-time) | 0.2.0, 2023-04-13 | Old on crates.io | Tied to iced |
| [`iced_anim`](https://github.com/Brady-Simon/iced_anim) | 0.3.1, 2026-01-01 | Small | Animated values for iced |
| [`dioxus-motion`](https://github.com/wheregmis/dioxus-motion) | 0.4.0, 2026-10-03 | Active | Tied to Dioxus |
| [`egui_animation`](https://github.com/lucasmerlin/hello_egui) | 0.15.0, 2026-12-02 | Maintained, calls itself experimental | Easing helpers for egui |
| [`gpui-animation`](https://github.com/chi11321/gpui-animation) | 0.3.1, 2026-12-25 | New, 461 recent downloads | Tied to GPUI |
| [`spanda`](https://docs.rs/spanda) | 0.9.3, 2026-04-11 | 36 recent downloads | Spring keeps velocity on a new target |
| [`aura-anim-core`](https://github.com/krteke/aura-anim-iced) | 0.3.1, 2026-07-25 | 109 recent downloads | Spring with retarget |
| [`skspring-rs`](https://docs.rs/crate/skspring-rs/0.1.0) | 0.1.0 | Small | Port of a known damped spring solver |
| [`bevy_tweening`](https://github.com/djeedai/bevy_tweening) | 0.17.0, 2026-11-01 | Active | Tied to Bevy |

Recommendation: write it. The project needs an exact spring, an eased value, a clock and a set of tokens. A dependency would cover the easy part and leave the clock, idle detection, reduced motion and speed setting to the app. GPUI's [`spring.rs`](https://github.com/zed-industries/gpui/blob/main/crates/gpui/src/spring.rs) is worth reading: it steps analytically, preserves velocity, and includes a variant for a moving target that avoids lag that depends on frame rate. Copying from it needs the Apache-2.0 notice.

## 5. What each toolkit offers

wgpu 31.0.1 is current (2026-12-05). A toolkit on another major version forces the media canvas onto that version, since a shared device needs the same crate version.

| Toolkit | Version | Overlay above everything | Rounded clip on the GPU | External wgpu texture | Spring with velocity | Reduced motion |
| --- | --- | --- | --- | --- | --- | --- |
| egui | 0.38.1, wgpu 30 | Yes, foreground layer | Textured rounded rectangle, radius in whole px | Yes | No | None found |
| iced | 0.14.0, main branch on wgpu 30 | Yes, stack, overlay and `float` | Images only, clip region otherwise square | Through the shader widget | No | None found |
| Slint | 1.19.1, wgpu 30 behind an unstable feature | Yes, last element in the window | Yes | Yes, both ways | Yes | Windows and Android |
| GPUI | 0.3.0, Direct3D 11, Metal and wgpu | Yes, deferred elements | Images yes | No, macOS video buffers only | Yes | App flag |
| Masonry, Xilem | 0.5.0, wgpu 30 | Yes, visual layers | Yes, through Vello | Open request | No | None found |
| Freya | 0.5.4 stable, 0.6 alpha | Yes, layers | Yes, through Skia | Open request | No | None found |
| Dioxus Native | 0.8 alpha, wgpu 30 | Yes, CSS stacking (unverified) | CSS (unverified) | Example in repository | No | Unverified |
| Makepad | 1.0.0 on crates.io, repository ahead | Yes | Own shaders | Uses its own graphics backends | No spring found | None found |
| Custom wgpu | 31 | Yes | Yes | Native | Own engine | Own code |

"None found" is the result of a code search and may miss other names.

### egui

- `animate_bool` and `animate_value_with_time` interpolate linearly over a fixed time from the current value, so speed jumps on a new target ([source](https://github.com/emilk/egui/blob/main/crates/egui/src/animation_manager.rs)).
- A textured `RectShape` takes texture coordinates and a corner radius. The radius is stored in whole units ([source](https://github.com/emilk/egui/blob/main/crates/epaint/src/corner_radius.rs)), so an animated radius would step. The flight should use a wgpu paint callback instead.
- Layers accept a scale and translation, so a panel or the grid can move as a whole.
- It repaints on request and is idle otherwise. The first frame after idle has been measured as much shorter than the refresh interval ([#8141](https://github.com/emilk/egui/issues/8141)). An animation clock must not trust that first time step.
- Verdict: can do the full morph in a paint callback on the foreground layer. Both screens must be laid out while they are visible together.

### iced

- 0.14 has an `Animation` type built on `lilt`, reactive drawing, and a `float` widget that scales and moves content above its siblings ([changelog](https://github.com/iced-rs/iced/blob/master/CHANGELOG.md)).
- Images have opacity and `border_radius`, which the code comments say applies to the clip bounds. A worker thread decodes and uploads images, and `image::allocate` reports when a texture is ready for the next frame ([PR 3092](https://github.com/iced-rs/iced/pull/3092)).
- The official [gallery example](https://github.com/iced-rs/iced/blob/master/examples/gallery/src/main.rs) animates a thumbnail grid with zoom on hover, fades and a viewer. It is the closest existing Rust sample to this app.
- The shader widget receives the device, queue and render pass, so the flight fits there.
- Verdict: can do the full morph with a shader widget on top of a `stack`. Rectangles come from the app's own grid layout.

### Slint

- `animate` works on lengths, numbers, colours and brushes. The `spring` curve keeps velocity when the target changes. Its bounce must be a literal number, and no way to pass in a gesture's velocity was found.
- `absolute-position` gives an element's place in the window, which solves the source rectangle ([reference](https://github.com/slint-ui/slint/blob/master/docs/astro/src/content/docs/reference/common.mdx)).
- Version 1.19 removed a limit of about 60 fps on fast displays and stopped redrawing windows because another one animates ([changelog](https://github.com/slint-ui/slint/blob/master/CHANGELOG.md)).
- wgpu textures can be used as images and the app can draw through a rendering notifier. Both sit behind a feature that may change in minor releases ([documentation](https://docs.rs/slint/latest/slint/wgpu_30/index.html)).
- Verdict: can do the full morph. Drags need the project's own spring driving properties from Rust.

### GPUI

- `with_spring` keeps position and velocity across target changes. `with_animation` covers fixed curves, and both respect `App::reduce_motion` ([source](https://github.com/zed-industries/gpui/blob/main/crates/gpui/src/elements/animation.rs)). This is the best built-in animation API in the group.
- Image sprites have opacity and corner radii. Transforms exist only for glyph and SVG sprites. General transforms are open pull requests ([#454](https://github.com/zed-industries/gpui/pull/454), [#851](https://github.com/zed-industries/gpui/pull/851)).
- Its external surface type accepts only CoreVideo buffers on Apple systems. Requests for external textures ([#14](https://github.com/zed-industries/gpui/issues/14)) and for hosting inside a wgpu app ([#11](https://github.com/zed-industries/gpui/issues/11)) are open. One user reports 16 to 25 frames shown per second for 4K30 video through the CPU path (same issue #14).
- Images have no mip levels, so large pictures drawn small alias ([#439](https://github.com/zed-industries/gpui/issues/439)). A morph from thumbnail size would show this unless the texture is chosen by size.
- Verdict: still image morph yes, video and 3D no without a fork. Ruled out for this design while #14 is open.

### Masonry, Xilem and Vello

- Masonry has a plan of visual layers, each with a transform, and an "External" kind for outside content ([source](https://github.com/linebender/xilem/blob/main/masonry_core/src/app/visual_layers.rs)). Current hosts skip the external layers, and custom textures in widgets are an open issue ([#1319](https://github.com/linebender/xilem/issues/1319)).
- Animation frames that skip layout are also open ([#368](https://github.com/linebender/xilem/issues/368)). The README calls Xilem experimental.
- Vello itself can draw the panels and icons in a custom layer.
- Verdict: the right structure, unfinished. Usable for the flight only with changes to the host.

### Freya

- [`Portal`](https://github.com/freya-rs/freya/blob/main/crates/freya-components/src/portal.rs) moves an element with a given id between places in the tree and animates its area on a chosen layer. It uses easing with a default of 750 ms and carries no velocity.
- Drawing is Skia on OpenGL, Vulkan or Metal. Importing textures from a wgpu renderer is open ([#2232](https://github.com/freya-rs/freya/issues/2232)).
- Verdict: morphs widgets with one component. The wgpu media canvas has no supported path in.

### Dioxus Native

- It draws CSS through Blitz. Animation work is in progress, including moving transitions to a new base ([#1115](https://github.com/DioxusLabs/blitz/issues/1115), [#1120](https://github.com/DioxusLabs/blitz/issues/1120)). It is an alpha release. View Transitions support is unverified.
- Verdict: too early.

### Makepad

- An animator with named states drives shader inputs, which suits hover and icon effects ([source](https://github.com/makepad/makepad/blob/main/widgets/core/src/animator.rs)). It has its own graphics backends and shader language, so the project's wgpu canvas would have to be rewritten.
- Verdict: capable of the effect, wrong base for a wgpu media canvas.

### Custom wgpu scene layer

The flight, media canvas, scrim and shadow can live in one small renderer in any toolkit that gives access to the render pass. A complete custom toolkit would also need text, focus, accessibility, menus and input methods. The motion requirement does not justify that work.

## 6. Frame pacing

### Rates

A 120 Hz display allows 8.3 ms per frame, 144 Hz allows 6.9 ms and 240 Hz allows 4.2 ms. The morph itself is a few quads and costs little. The risk comes from layout, uploads and presentation.

### wgpu

- `Fifo` is supported everywhere and shows no tearing. `desired_maximum_frame_latency` maps to `SetMaximumFrameLatency` on DirectX 12 and to swapchain length on Vulkan and Metal ([source](https://github.com/gfx-rs/wgpu/blob/trunk/wgpu-types/src/surface.rs)). Start with `AutoVsync` and a latency of 1, and use 2 if frames drop.
- `Mailbox` lowers latency where it exists, but it draws frames that nobody sees. Avoid it for a battery powered viewer.
- On Windows prefer DirectX 12. wgpu 27 notes extremely poor `Fifo` pacing on AMD and Nvidia Vulkan drivers and a workaround. wgpu 31 adds a DXGI swapchain for Vulkan as an option ([changelog](https://github.com/gfx-rs/wgpu/blob/trunk/CHANGELOG.md)).
- wgpu 31 rebuilds the swapchain on every `configure`, which costs over 100 ms per window resize step in one report ([#11502](https://github.com/gfx-rs/wgpu/issues/11502)). This hits full screen changes and pinned panels. Stay on 30 until it is fixed. wgpu 30 has a smaller regression in present time ([#9937](https://github.com/gfx-rs/wgpu/issues/9937)).
- wgpu has no portable presentation timing or scheduling. The investigation has been open since 2022 ([#2869](https://github.com/gfx-rs/wgpu/issues/2869)).

### winit and each OS

- winit has no frame source tied to the display ([#2412](https://github.com/rust-windowing/winit/issues/2412)). The issue notes that Wayland clients should use frame callbacks instead of relying on the graphics API to block. `pre_present_notify` provides that on Wayland and must be called before every present.
- Windows: moving or resizing a window runs a modal loop, and an app that keeps redrawing makes the window lag behind the pointer ([#4708](https://github.com/rust-windowing/winit/issues/4708)). Finish all flights when a window move starts.
- macOS: ProMotion displays lower their rate when an app skips frames. Zed presents repeated frames for one second after input to hold 120 Hz (https://zed.dev/blog/120fps). FastMedia should do so during a flight and for 250 ms afterwards, which keeps its idle rule. A display link pull request for winit was closed ([#4776](https://github.com/rust-windowing/winit/pull/4776)). GPUI also tracks display link problems ([#682](https://github.com/zed-industries/gpui/issues/682)), so this area needs testing on a real machine.
- X11: no reliable per window callback in winit. Behaviour with mixed refresh rates is unverified.

### Clock

- Read the time once per frame and give the same value to every animation.
- Predict the display time as the last present plus one refresh interval, when known. Otherwise use the frame start time.
- On the first frame after idle, use one refresh interval as the step. A real gap of several seconds would finish the animation at once.
- Limit a step to two refresh intervals during a flight. After a stall the picture then continues from where the eye last saw it and does not jump ahead.
- Variable refresh displays need no special path, because the springs accept any time step.

### Measuring

Record for every flight: number of frames, longest interval between presents, intervals above 1.5 times the refresh interval, and time from input to first present. Show them in the timing overlay the landscape study already proposes. GPU time comes from timestamp queries where supported. `PresentMon` on Windows gives a view from outside the process.

Targets (proposal): no missed frame in 95% of flights on the reference machine at 120 Hz, and first movement on the next displayed frame.

### Uploads

A 24 megapixel picture is 96 MB as 8-bit RGBA. One `write_texture` call copies it to staging memory on the calling thread and allocates that memory each time ([documentation](https://docs.rs/wgpu/latest/wgpu/struct.Queue.html)). At 10 GB/s, an assumed rate, the copy alone takes about 10 ms, longer than a frame at 120 Hz.

Rules:

1. Decode to the size needed on screen first. A 3840 x 2160 texture is 33 MB.
2. Fill mapped staging buffers on worker threads. The render thread only records copy commands. `StagingBelt` or a small pool avoids new allocations.
3. Copy at most 8 MB per frame while a flight is active, in horizontal bands, then switch textures when complete.
4. Create mip levels for the current picture in later frames, or on the CPU before upload. A display size texture needs none for the final size, but it does need one or more for the start of a close flight, or shrinking will shimmer. The thumbnail serves as the smallest level.
5. Free large textures after the flight ends.
6. Compile every pipeline used by a flight at start-up, after the first image is shown.

### System compositor animation

- Windows: DirectComposition animates layers independently of the UI thread ([documentation](https://learn.microsoft.com/en-us/windows/win32/directcomp/directcomposition-portal)), and wgpu can present into a supplied visual.
- macOS: Core Animation does the same with `CALayer`.
- Linux: Wayland clients can place subsurfaces but have no animation interface, and X11 has none (general knowledge, unverified).

This would keep a flight smooth even if the UI thread stalls. It needs three implementations, an extra surface per picture, and care to change layers and window content in the same frame. Extra layers can also stop a window from being shown directly by the display hardware, which costs latency and power (https://raphlinus.github.io/ui/graphics/2020/09/13/compositor-is-evil.html). Do not use it. Keep the UI thread free instead.

## 7. Effects

| Effect | Cost and use |
| --- | --- |
| Dimming | One full window quad in the canvas colour. Use it. |
| Rounded clip | One distance evaluation per pixel. Use it. |
| Shadow under the flying picture | Analytic blurred rectangle in the same shader, no blur pass. Use it for drags only. GPUI and Vello both draw shadows this way. |
| Cross fade | Two texture reads per pixel for 80 ms. Use it. |
| Backdrop blur | Several passes over the window and a full redraw behind the panel. The spec excludes it, and the morph does not need it. |
| Stretch or liquid distortion | Deforms the user's picture. Exclude it. |
| Play to pause icon | Two four-cornered shapes whose corners interpolate over 120 ms. Eight points in a small shader or path. Include it later as the only shape morph. A font glyph cannot be interpolated. |

### Lottie and Rive

- [`velato`](https://github.com/linebender/velato) 0.13.0 draws Lottie through Vello. Text, embedded images, dashes and some layer effects are missing.
- [`rive-rs`](https://github.com/rive-app/rive-rs) carries a notice that Rive no longer supports or maintains it. The official runtime is C++ ([rive-runtime](https://github.com/rive-app/rive-runtime), MIT).

Use neither for the interface. It has no illustration that needs them, and each adds a renderer or a C++ build. Viewing `.lottie` and Lottie JSON files as media is a separate format question.

## 8. Architecture proposal

### Parts

```
motion/
  spring.rs       exact spring step
  value.rs        Animated<T>, Eased<T>
  clock.rs        frame time, speed, reduced motion, idle state
  tokens.rs       every duration and spring in one place
transition/
  coordinator.rs  current flight, sources, targets, hidden cell
  flight.rs       geometry, blend, scrim, drag state
render/
  flight.wgsl     two textures, crop, radius, blend, shadow
```

The `motion` module depends on no toolkit and no GPU, so tests can run it with a fixed time step.

### Value types

```rust
struct Spring { response: f32, damping: f32 }

struct Animated<T> { value: T, velocity: T, target: T, spring: Spring }
// set_target(t)      keeps value and velocity
// set_velocity(v)    from a gesture
// snap(t)            sets value and target, velocity 0
// step(dt) -> bool   true while moving

struct Eased<T> { from: T, to: T, start: Time, duration: f32, curve: Curve }
```

Movement uses `Animated`. Opacity uses `Eased`, or is derived from the progress of a movement. An `Animated` value is at rest when it is within 0.25 physical px of the target and moves less than 5 px/s. It then takes the exact target value.

### Coordinator

There is at most one flight. It owns shared handles to its textures, so eviction from a cache cannot blank it.

```rust
enum Phase { Idle, Opening, Dragging, Settling, Closing }

struct Flight {
    item: ItemId,
    phase: Phase,
    centre_x: Animated<f32>, centre_y: Animated<f32>, width: Animated<f32>,
    crop: Animated<Rect>, radius: Animated<f32>,
    old: TextureRef, new: Option<TextureRef>, blend: Eased<f32>,
}

trait MorphEndpoint {
    fn rect_for(&self, item: ItemId) -> Option<Rect>;   // None gives the fade
    fn content_rect_for(&self, item: ItemId) -> Option<Rect>;
    fn texture_for(&self, item: ItemId) -> Option<TextureRef>;
    fn reveal(&mut self, item: ItemId);                 // scroll before closing
    fn set_hidden(&mut self, item: Option<ItemId>);
}
```

The grid, list, filmstrip, Library rows, audio bar and viewer canvas each implement `MorphEndpoint`. Identify items by `ItemId`, never by widget or row index.

Ask for the target rectangle on every frame. A resized window or changed layout then moves the target, and the spring follows. A resize while at rest snaps.

### Sequence for opening

1. Press on a cell: start the decode at display size.
2. Activation: the app switches to viewer state, keyboard focus moves, and the counter and name change. This happens before any animation.
3. Same frame: read the source rectangle, hide the cell, create the flight with the thumbnail, and draw it.
4. Following frames: step the springs, draw browser, scrim, flight and viewer chrome in that order.
5. A larger texture arrives: start the 80 ms blend.
6. At rest: the viewer canvas draws the picture, the flight is dropped and the browser is no longer drawn.

### Closing and interruption

- Close: the app switches to browser state, `reveal` runs, and the flight starts from the canvas's current rectangle and crop, including any zoom and pan.
- Esc during opening: set the target to the cell. Position and speed carry on.
- Opening the same item during closing: set the target to the canvas again.
- Opening another item during closing: land the first at once and start a new flight.
- Next or previous during opening: land at once, then cut.
- Pointer press on the flying picture: `Dragging` starts from its current place.
- Any other command runs normally. The flight is never a reason to ignore or queue input.
- The minimised or covered window, a window move, a scale change or a lost device ends the flight at its target.

### Render loop

```
on frame:
  now = clock.begin(predicted_present)
  apply input, then app state
  moving = coordinator.step(dt) | panels.step(dt) | ...
  take finished uploads within the frame budget
  draw browser if visible, scrim, media or flight, chrome
  present
  if moving or playing or uploading for a flight: request the next frame
  else: sleep until an event
```

The scrim's opacity follows the flight's scale progress, limited to 0 to 1. At full opacity it equals the canvas colour. With an overshoot it stays at 1.

Hit testing uses the final layout from the first frame. Controls therefore work before they have finished appearing.

The accessibility tree also changes at the first frame. It never reports the flying picture as an item.

### Settings

- Animation: On, Reduced, Off. The default follows the OS.
- Animation speed: 0.5x to 2x in steps of 0.25. The clock multiplies its step by this value, which covers springs and curves.
- A hidden developer value of 0.1x helps with checking flights by eye.

Reduced motion per system:

| System | Source |
| --- | --- |
| Windows | `SPI_GETCLIENTAREAANIMATION` ([documentation](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-systemparametersinfoa)) or `UISettings.AnimationsEnabled` ([documentation](https://learn.microsoft.com/en-us/uwp/api/windows.ui.viewmanagement.uisettings.animationsenabled)) |
| macOS | `accessibilityDisplayShouldReduceMotion`, with a change notification ([documentation](https://developer.apple.com/documentation/appkit/nsworkspace/accessibilitydisplayshouldreducemotion)) |
| Linux | `org.freedesktop.appearance` `reduced-motion` through the settings portal ([documentation](https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Settings.html)) |

The crate [`mundy`](https://docs.rs/mundy/) 0.2.3 (2026-04-30) reads reduced motion across platforms and streams changes. It is a better use of a dependency than an animation crate. Its coverage on each system should be tested.

Under Reduced, the morph becomes an 80 ms fade with no movement, panels fade, zoom and fit changes jump, and dragging still follows the hand because the user drives it.

## 9. Animated interactions

"Spring 0.28, 1.0" means response in seconds and damping ratio.

| Interaction | Motion | Parameters |
| --- | --- | --- |
| Open from grid, list, Library or Look | Morph from cell to canvas | Spring 0.28, 1.0 |
| Close to grid or end Look | Morph from canvas to cell | Spring 0.24, 1.0 |
| Close with no source rectangle | Scale to 0.94 and fade | 120 ms, ease out |
| Open from the OS | None. The file is on the first frame. | 0 |
| Scrim | Follows the flight's scale progress | none |
| Browser chrome out, viewer chrome in | Fade with the scrim. Chrome in starts at 50%. | none |
| Thumbnail to larger texture in flight | Blend | 80 ms, linear |
| Poster to video, thumbnail to 3D view | Blend | 80 ms, linear |
| Video or 3D view to thumbnail on close | Blend between 60% and 90% of progress | none |
| Drag to dismiss | One to one. Scale falls to 0.65 and scrim to 0 at a drag of half the window height. | none |
| Release and close | Morph with pointer velocity | Spring 0.30, 0.85 |
| Release and return | Back to the fitted place with pointer velocity | Spring 0.30, 0.85 |
| Next, previous, first, last | None | 0 |
| Slideshow | Cut, or the optional cross fade | 0, 200, 400 or 800 ms |
| Wheel or key zoom step | Zoom at the pointer in logarithmic scale | Exponential approach, time constant 40 ms |
| Fit mode change, 100% toggle | Rectangle change | Spring 0.18, 1.0 |
| Hold for 100% | None. It is used to check focus. | 0 |
| Pinch, pan, orbit, scrub, sliders | Follow the input | none |
| Edge panel in | Slide 16 px with a fade | Spring 0.18, 1.0 |
| Edge panel out | Fade and slide 8 px | 100 ms, ease out |
| Pin a side panel | Media moves to its new fitted rectangle | Spring 0.22, 1.0 |
| Enter compare | Current picture moves to its pane, the others fade in | Spring 0.24, 1.0, fade 100 ms |
| Leave compare | Active picture grows to the canvas | Spring 0.24, 1.0 |
| Full screen | Cut by default. Section 11 has a trial version. | 0 |
| Filmstrip follows the current item | None when moving by key | 0 |
| Menu, palette, dialog | None in, fade out | 0 and 80 ms |
| Thumbnail size change | None | 0 |
| Drag to reorder | Other rows make room | Spring 0.18, 1.0 |
| 3D preset views and focus | Camera moves | Spring 0.30, 1.0 |
| Play and pause icon | Shape morph, after the MVP | 120 ms |

Notes:

- The exponential zoom covers 19% of the step in the first 8.3 ms and 34% in the first 16.7 ms, so the zoom is visibly under way on the next frame. It reaches 95% after 120 ms. A critically damped spring starts from zero speed and would feel later. Keep the point under the pointer fixed on every intermediate frame. Several notches add to the target.
- For trackpad pinch and precise scrolling, apply the input directly. A second layer of smoothing adds delay.
- Key repeat on any command cancels its animation. A held zoom key follows its target with no waiting.
- Keyboard opening uses the same morph as the mouse. This departs from the advice never to animate keyboard actions, because opening is less frequent than next or previous and input already goes to the viewer. A setting "Morph when opening with a key" can turn it off.

### Drag to dismiss and existing gestures

The spec already uses pointer gestures on a fitted picture, so the drag needs a clear place:

| Input | Proposal |
| --- | --- |
| Touch | Swipe down on a fitted item |
| Trackpad on macOS and Wayland | Two finger swipe down, or pinch in below the fitted size |
| Trackpad on Windows | winit reports wheel messages as line steps with no start or end ([source](https://github.com/rust-windowing/winit/blob/master/winit-win32/src/event_loop.rs)). There is no way to follow the gesture without extra Windows code. Leave it out of the MVP. |
| Mouse on an image | A downward drag of 8 px before the 180 ms hold starts. Off by default, because the hold gesture owns this input. |
| Mouse on a video | Not available, since a left drag moves the window |

Zoomed pictures pan. A dismiss can start only at the fitted size.

## 10. Suggested edits to ui-spec.md

### Section 1, principle 4

Replace the first sentence with:

> 4. Nothing moves the media except the user. Opening, closing, zooming and changing the layout are the user's actions, and the media may move to its new place because of them.

### Section 1, Excluded

Remove "springs". Replace "scaling on hover" with "scaling on hover, movement that overshoots after a click, stretching or distorting media".

### Section 3, Windows and modes

Replace "one window makes it a single frame change with nothing to place, focus or lose behind another window" with:

> one window lets the chosen frame grow into the viewer and return to its place, with nothing to place, focus or lose behind another window. The new mode takes input from the first frame.

After "Returning to the browser selects the item last viewed and scrolls it into view only if it is off screen", add:

> The scroll is instant and happens before the closing movement starts. The item's place in the grid stays empty while the item is open or moving.

### Section 7, Listing and files

Replace "Each step swaps without a fade or a change of position" with:

> Each step swaps without a change of position. A step that arrives while the item is still moving blends over 80 ms, and later steps swap without a fade.

### Section 12, opening text

Replace "Durations are maximums. Values live in one file." with:

> Motion shows where an item came from and where it went. It never delays input: the new state is active on the first frame, and every movement can be interrupted, reversed or skipped. Spring values are given as response in seconds and damping ratio. Values live in one file.

### Section 12, table

Replace these rows:

| What | Duration | Easing |
| --- | --- | --- |
| Browser to viewer, Look | Spring 0.28 | damping 1.0 |
| Viewer to browser | Spring 0.24 | damping 1.0 |
| Viewer to browser without a place to return to | 120 ms, scale to 0.94 with a fade | ease out |
| Entering and leaving full screen | 0 (the OS may animate its own window) | none |
| Fit mode change, 100% toggle | Spring 0.18 | damping 1.0 |
| Wheel or key zoom step | 95% in 120 ms, retargets at once | exponential |
| Edge panel in | Spring 0.18, slides 16 px with a fade | damping 1.0 |
| Edge panel out | 100 ms fade, slides 8 px | ease out |
| Reordering by drag | Spring 0.18 | damping 1.0 |
| 3D preset views and focus | Spring 0.30 | damping 1.0 |

Add these rows:

| What | Duration | Easing |
| --- | --- | --- |
| Thumbnail to full picture, video or 3D view while moving | 80 ms blend | linear |
| Media refit after pinning a panel | Spring 0.22 | damping 1.0 |
| Enter and leave compare | Spring 0.24 | damping 1.0 |
| Release after dragging an item away | Spring 0.30, starts at the pointer's speed | damping 0.85 |
| Hold for 100% | 0 | none |

Keep the row "Item to item in the viewer: 0".

### Section 12, text after the table

Replace the paragraph starting "Never animated" with:

> Never animated: the change from one item to the next, thumbnails arriving, list changes after a refresh, counters, scrubbing, anything on launch. Movement after a click or key does not overshoot. Movement after a throw may overshoot slightly. A movement that is reversed or redirected continues from its current place and speed.
>
> Opening morph: the thumbnail itself moves from its place in the grid to the fitted place in the viewer, above both. The grid fades to the canvas colour behind it. Larger versions of the picture replace the thumbnail as they arrive, and the movement never waits for them. Next, previous or any other command during the movement takes effect at once.

Replace the reduced motion paragraph with:

> With reduced motion set in the OS, items open and close with an 80 ms fade and no movement. Zoom, fit, panel and 3D view changes are immediate, other fades take 80 ms, and smooth scrolling is off. 3D animation and animated images start paused. Direct dragging still follows the pointer.

### Section 12, latency targets

Replace the row "Browser from viewer" and add one:

| Action | Target |
| --- | --- |
| Open or close, first movement | Next displayed frame |
| Browser usable after closing starts | Next displayed frame, with cached thumbnails |
| Opening morph | No missed frame in 95% of openings on the reference machine at 120 Hz |

### Section 13, Settings

Add to Appearance: "motion (follow the system, on, reduced, off), animation speed 0.5x to 2x".

### Section 9 and section 14

- Section 9: add "swipe down closes a fitted item" to Touch, and "a two finger swipe down or a pinch in below the fitted size closes the item, on systems that report gesture start and end" to Trackpad.
- Section 14: add the requirements in section 12 of this file.

## 11. Build order and tests

1. `motion` module with unit tests: the result is the same at 60, 120 and 240 steps per second, velocity is continuous at a new target, and rest is reached.
2. A prototype with a grid of 500 real thumbnails and stills only: open, close, reverse, next in flight. Build it in each shortlisted toolkit, since it also tests the shared device, overlay and idle behaviour.
3. Texture blend with 24 and 100 megapixel files while the frame recorder runs.
4. Scroll before close, filter, resize in flight, window scale change.
5. Video, then audio covers, then 3D.
6. Drag to dismiss on touch and macOS.
7. Full screen trial: on the first full screen frame, draw the media at its old place on the monitor and spring it to the new one with 0.24, 1.0. Keep it only if the switch is clean on each system. macOS native full screen animates its own window, so it stays a cut there.

Record flights at 0.1x speed and look for: an edge that jumps at landing, a colour change at the blend, an empty cell that shows late, a double picture, and an outline that arrives before the picture.

## 12. Toolkit checklist

Score 0 (impossible or needs a fork), 1 (works with workarounds), 2 (supported).

Required:

1. The app can draw custom wgpu content on the same device as the interface, in a layer above all widgets.
2. Textures for images, video frames and 3D are usable without a CPU copy.
3. Widget or cell rectangles are available in window coordinates in the same frame as layout.
4. Two screens can be visible together, or one can be kept as a texture, during a flight.
5. The app controls the time step or receives a frame callback at the display rate, with no 60 fps limit.
6. It draws no frames when idle, and the first frame after idle is not mistimed.
7. An animation frame can repaint without rebuilding the full layout, or that rebuild fits in 2 ms with a grid of 200 visible cells.
8. Input is processed during animation, with hit testing against the new layout.
9. Uploads and pipeline creation can happen away from the critical frame.
10. Pointer events carry timestamps, and touch and trackpad events carry start and end where the OS has them.

Useful:

11. Rounded clip and opacity for whole groups of widgets.
12. Transform of a widget subtree on the GPU.
13. Springs that keep velocity and accept a starting velocity.
14. Reduced motion detection on three systems.
15. Present mode and frame latency can be configured.
16. A frame time tool.

First scores from the sources in section 5, to be confirmed by the prototype. A question mark means not established.

| Requirement | egui | iced | Slint | GPUI | Masonry | Freya | Makepad | Custom |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| 1 Custom wgpu overlay | 2 | 2 | 1 | 0 | 0 | 0 | 0 | 2 |
| 2 Shared textures | 2 | 1 | 2 | 0 | 0 | 0 | 0 | 2 |
| 3 Rectangles | 2 | 1 | 2 | 2 | 2 | 2 | 2 | 2 |
| 5 Display rate | 2 | 2 | 2 | 2 | ? | ? | ? | 1 |
| 6 Idle | 1 | 2 | 2 | 1 | ? | ? | ? | 2 |
| 7 Repaint only | 0 | 1 | 2 | 1 | 0 | ? | 2 | 2 |
| 13 Springs | 0 | 0 | 1 | 2 | 0 | 0 | 0 | 2 |
| 14 Reduced motion | 0 | 0 | 1 | 1 | 0 | 0 | 0 | 1 |

GPUI scores 1 for idle because its X11 refresh loop is reported to run while a window is idle, with an open fix ([#744](https://github.com/zed-industries/gpui/pull/744)). egui scores 0 for repaint only because it rebuilds the interface each frame, which may still fit the time limit with a virtual grid.

For the morph, items 1 and 2 decide. Springs and reduced motion are cheap to add in the app, and a missing shared texture is not.

## 13. Decisions needed

1. Should opening with Enter or Space morph like a double click? Proposed: yes, with a setting.
2. Is short smoothing of the zoom step accepted, given that the current spec makes zoom instant? Proposed: yes, 120 ms.
3. May a mouse drag close an image, given that press and hold already means 100%? Proposed: off by default.
4. Should thumbnails stay square cornered in flight? Proposed: yes.
5. Should video sound start in flight or at landing? Proposed: with the first frame.
6. Is a slight overshoot after a throw acceptable? Proposed: yes, with damping ratio 0.85.

## 14. Gaps in this research

- No toolkit or crate was run. Scores and frame costs need the prototype.
- The Photos app's exact values, and motion values for Arc and Linear, were not found.
- macOS trackpad and display link behaviour in each toolkit was not tested.
- X11 with several refresh rates, and touch on Linux, are unverified.
- The licence terms of toolkits are left to the architecture study.
