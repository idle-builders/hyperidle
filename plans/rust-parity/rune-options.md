# Rune's options in the native app

Rune is taken with `default-features = false` (`applications/native/Cargo.toml`). An option left out does not fail the build: what needs it does nothing, or less. Read at Rune `307a983` (`crates/rune/Cargo.toml`). Read this again when the revision changes.

## Switched on by this check

| Option | Without it | What fails when it is lost |
|---|---|---|
| `native-file-dialog` | "Add a folder" did nothing | `tools/app-mac/test.sh` (the built program names `NSOpenPanel`) |
| `aat` | Emoji made of several signs came apart: 👨‍👩‍👧‍👦 as four, flags as two letters, skin tones beside the hand | `design::doc_tests::emoji_made_of_several_signs_are_drawn_as_one` |
| `animated` | GIF, WebP and PNG in a review stood still | `review::parts::picture_tests` |
| `icc` | Display P3 pictures (Mac screenshots) read as sRGB | same |
| `avif`, `ico` | Those pictures showed only their words | same |
| `svg-raster` | Pictures inside an SVG were blank | same |
| `svg-text` | An SVG chart had no words. The app hands Rune Helvetica, Times, Courier and Menlo from the Mac | same |

On this Mac, enabling each option separately against the previous native manifest (`cargo tree -e normal`) added just one package across all eight options. `avif` adds Rune’s own `rune-avif-parse` and reuses `libc`. Each of `native-file-dialog`, `aat`, `animated`, `icc`, `ico`, `svg-raster` and `svg-text` adds zero packages. `svg-text` reuses `rune-font`. The app reads GIF repeat counts with the same `rune-codecs` already used by Rune.

## Already on

| Option | Used for |
|---|---|
| `png` `jpeg` `gif` `webp` `bmp` `svg` | Review pictures |
| `desktop-shell` (brought by `macos-standard-menus`) | Startup and crash boxes, opening links and folders |
| `accessibility`, `text-edit` (with `text-selection`), `virtual-list`, `layer-effects`, `uber-shaders`, `woff2`, `metal-backend` | Screen reader, fields, long lists, blur and shadows, the app's fonts, drawing |

Rune also enables `full-runtime` for the window, `text-full` for fonts, `a11y-tree` for accessibility and `icons` for SVG. `desktop-shell` brings `animated-icons`, `app-drag`, `css-grid`, `terminal-grid` and `memory-inspect` together. They cannot be disabled separately while keeping the Mac menus and folder picker.

## Left off

| Option | Why |
|---|---|
| `retained-paint`, `partial-damage` | Speed and energy only. Headless frames took 0.03–0.05 ms while scrolling with and without `retained-paint`; that leaves out the graphics chip, so `partial-damage` is not measured. Measure in a real window before switching on |
| `autohint`, `tt-hinting` | macOS and the old app's browser do not fit text to pixels. The app uses grayscale smoothing |
| `apple-private-apis` | Private Apple calls. One difference: a double click in Japanese may take a shorter word than the old app |
| `macos-background-cursor`, `macos-backdrop` | Private Apple calls; nothing in the app asks for them |
| `media`, `macos-media`, `audio-decode`, `ogg-audio`, `native-surface`, `speech`, `spellcheck`, `hunspell`, `pdf-preview` | Sound, speech, spelling and web pages are the app's own parts (`crates/audio`, `speech/`, `crates/spell`, `crates/viewer`) |
| `jxl`, `heif`, `exr` | The old app's browser does not show them either |
| `jpeg-encode`, `static-html-snapshot`, `json`, `headless`, `devtools`, `cpu-boot`, `embedded-fonts`, `metal-wgsl-compiler` | Nothing in the app calls them; it brings its own fonts and has no shaders of its own |
| `text-system`, `text-system-core`, `flat-core` | Smaller alternatives to the full runtime and text engine |
| `embedded-sans`, `embedded-inter`, `embedded-mono`, `segmenter-dictionaries` | The app supplies fonts. Mac word boundaries use the system segmenter |
| `wgsl-compiler`, `wgpu-metal-fallback`, `metal-ray-query`, `gles`, `webgl` | No custom shader compilation or other graphics backend needed |
| `tooling`, `keys-overlay`, `frame-profile`, `alloc-sites`, `hot`, `split`, `test-*`, `text-compare` | Development tools and macros unused in the shipped app. The picture comparison build enables `tooling` |
| `dbus`, `x11`, `jspi`, `web-*`, `wayland-*`, `windows-*`, `direct-*` | Other systems (`dbus` comes along with `native-file-dialog` and builds nothing on a Mac) |

Nothing to switch for: clipboard, saved passwords and drag out work without an option; the old app pastes no pictures, sets no Dock badge and opens no share sheet. Notices are `rune-notify`, which has no options, as `rune-http` and `rune-json` have none.

## Still not as the old app

- SVG words with no family, or `serif`, are drawn in Helvetica; the old app draws Times. Rune has one stand-in for all unnamed families.
- SVG words in a script these four fonts lack (Chinese, Japanese) are left out.
