# Bundled application background

The application backdrop is bundled into every build so the interface does not
request the artwork from Unsplash or any other host at runtime.

| Field | Value |
| --- | --- |
| File | `white-and-purple-abstract-painting.webp` |
| Title | white and purple abstract painting |
| Photographer | [Josep Martins](https://unsplash.com/@josepmartins) (`@josepmartins`) |
| Photo page | <https://unsplash.com/photos/white-and-purple-abstract-painting-l3-erg8nPRU> |
| Published | 2020-03-07 |
| License | [Unsplash License](https://unsplash.com/license) |
| Source CDN | <https://images.unsplash.com/photo-1583591900414-7031eb309cb6> |
| Derivative | Resized to 1280×1707, re-encoded as WebP quality 60, metadata stripped |

The image is embedded with `include_bytes!` in `src/components/theme.rs` and
injected from `DocumentHead` as a base64 `data:` URI for
`--app-background-image`. `styles/tailwind.css` paints it through fixed
`#main::before` and `#screens::before` layers using the active palette and
appearance mode's filter and fade tokens.

## Adding or changing a theme

The live palettes are Ocean (the default), Sumi, and Orange; each has a light
and a dark appearance mode. Every palette and mode pair has an explicit
`:root[data-theme="<palette>"][data-mode="<mode>"]` block in
`styles/tailwind.css` defining `--app-background-filter` and
`--app-background-fade`.

Adding a palette requires adding both `light` and `dark` blocks in that file so
the backdrop follows the new theme. The compiled-stylesheet test iterates every
`ThemePalette` and `ThemeMode`, so a missing pair fails the build. Update this
README as well whenever the artwork, credit, or derivative changes.
