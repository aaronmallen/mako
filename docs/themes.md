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
| `title` | Titles, names and the ring of what has the keyboard |
| `inactive_fg` | Hints, labels and other quiet text |
| `hi_fg` | The accent: the chosen button and bars |
| `selected_bg` | Marked rows: the one under the pointer, and the open tab |
| `cpu_box` | Edges of fields, boxes and lists |
| `div_line` | Inner lines: between rows, in a graph, and the empty part of a bar |
| `mako_ground` | Page behind the panels |
| `mako_shadow` | The shadow of a list or a window that opens |
| `mako_accent_ink` | Accent text: links and icons |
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
theme[main_bg]="#1d353f"
theme[main_fg]="#eaf4f3"
theme[title]="#ffffff"
theme[inactive_fg]="#a9c0c4"
theme[hi_fg]="#8fe08d"
theme[selected_bg]="#2b4954"
theme[cpu_box]="#6b909a"
theme[div_line]="#36535e"
theme[mako_ground]="#14272f"
theme[mako_shadow]="#0b181e"
theme[mako_accent_ink]="#a5eba3"
theme[mako_on_accent]="#10231a"
theme[mako_good]="#7be3ac"
theme[mako_warn]="#ffb37a"
theme[mako_bad]="#ff9797"
theme[mako_gem_blue]="#6cc6ff"
theme[mako_gem_gold]="#ffc83d"
theme[mako_gem_green]="#6ee7a8"
theme[mako_gem_pink]="#ff8fb3"
theme[mako_gem_coral]="#ff7f50"
theme[mako_gem_lime]="#b8e04a"
theme[mako_gem_teal]="#35d0c5"
theme[mako_gem_bone]="#e8dcc0"
```
