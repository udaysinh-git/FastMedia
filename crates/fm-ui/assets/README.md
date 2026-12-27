# Bundled fonts

The files are the unmodified originals. Their licences are beside them.

| File | From |
| --- | --- |
| `source-sans/SourceSans3-Regular.ttf`, `source-sans/SourceSans3-Semibold.ttf` | `TTF-source-sans-3.052R.zip` of release 3.052R of https://github.com/adobe-fonts/source-sans |
| `phosphor/Phosphor.ttf`, `phosphor/style.css` | `src/regular/` of https://github.com/phosphor-icons/web, tag v2.1.2 (commit 7085472) |
| `phosphor/Phosphor-Fill.ttf` | `src/fill/` of the same commit |

`phosphor/icons.txt` lists the icons in use. After a change run `cargo xtask gen-icons`, which reads
the code points from `style.css` and writes `src/theme/icon.rs`. Both weights share them.
