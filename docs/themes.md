# Themes

Open Options and press "Open folder". Put a btop `.theme` file there. Pick it under "Theme for dark" or "Theme for
light". Mode chooses which one you see. System follows your computer. Save an edit to see it in the window.

**If you cannot read Mako, rename or delete the file.** Mako shows its own colors until the file comes back.
The `themes` folder sits beside `config.toml`, by default here:

- Linux: `~/.config/mako/themes`
- macOS: `~/Library/Application Support/mako/themes`
- Windows: `%APPDATA%\mako\themes`

If you set `XDG_CONFIG_HOME`, look under `mako/themes` there. A custom settings path moves the folder too.
`MAKO_THEME_DARK` and `MAKO_THEME_LIGHT` each take a name without `.theme` and lock that choice in Options.
`mako-dark` and `mako-light` belong to Mako.

## The file

Write one color per line. Use `#RRGGBB` for red, green and blue in hex, `#BW` for one hex byte of gray, or three
numbers from 0 to 255 with spaces between them. `#808080`, `#80` and `128 128 128` give the same gray.
Start a comment with `#`. The last value of a name counts. An empty background takes the colors of the mode.

A file over 64 KB or with no color Mako knows is broken. Mako shows its own colors and keeps your choice. If some
lines work, the list names the bad lines and Mako fills the gaps.

## The colors

Mako shares the first eight names with btop. btop skips the names that start with `mako_`.

| Name | Use |
| --- | --- |
| `main_bg` | Panels |
| `main_fg` | Text |
| `title` | Titles and strong text |
| `inactive_fg` | Quiet text |
| `hi_fg` | Accent and focus marks |
| `selected_bg` | Marked rows |
| `cpu_box` | Edges |
| `div_line` | Inner lines |
| `mako_ground` | Page behind the panels |
| `mako_shadow` | Shadows |
| `mako_accent_ink` | Accent text |
| `mako_on_accent` | Text on the accent |
| `mako_good` | Good |
| `mako_warn` | Warning |
| `mako_bad` | Error |
| `mako_gem_blue`, `mako_gem_gold`, `mako_gem_green`, `mako_gem_pink` | First four host colors |
| `mako_gem_coral`, `mako_gem_lime`, `mako_gem_teal`, `mako_gem_bone` | Last four host colors |

Mako starts with its dark colors when white stands out more on the panel than black does. Otherwise it starts with
its light colors. It shades the panel for the page and shadow, mixes in text for inner lines and accent for marked
rows, and uses quiet text for edges. Accent text starts with the accent. Text on it takes black or white. Graph
colors supply green, orange and red for states when their hues fit. Their usual saturation sets that of the hosts.

Mako moves colors toward white or black to keep text at least 4.5 to 1 against its backgrounds and marks at least
3 to 1 where it can. It also keeps the marked row close to the panel. **One valid `mako_` color tells Mako to keep
the colors you wrote**, even if they are hard to read. It still works out missing colors.

## A complete example

Save this as `harbor.theme`:

```text
theme[main_bg]="#162628"
theme[main_fg]="#f0ead6"
theme[title]="#ffffff"
theme[inactive_fg]="#a9bdb9"
theme[hi_fg]="#ffc83d"
theme[selected_bg]="#1f3d3c"
theme[cpu_box]="#4f7a78"
theme[div_line]="#23393b"
theme[mako_ground]="#0f1a1c"
theme[mako_shadow]="#060d0e"
theme[mako_accent_ink]="#ffd970"
theme[mako_on_accent]="#162628"
theme[mako_good]="#6ee7a8"
theme[mako_warn]="#ff9e64"
theme[mako_bad]="#ff6b6b"
theme[mako_gem_blue]="#6cc6ff"
theme[mako_gem_gold]="#ffc83d"
theme[mako_gem_green]="#6ee7a8"
theme[mako_gem_pink]="#ff8fb3"
theme[mako_gem_coral]="#ff7f50"
theme[mako_gem_lime]="#b8e04a"
theme[mako_gem_teal]="#35d0c5"
theme[mako_gem_bone]="#e8dcc0"
```
