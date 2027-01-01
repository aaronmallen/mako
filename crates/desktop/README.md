# mako

`mako` is the desktop app: the window, its screens and the keys that work in it. This crate builds the program that
people download.

## Why it exists

It holds all that needs a window, and nothing else. `mako-monitor` connects to the hosts and keeps their history, so
that work can be tested with no window, and a slow host cannot hold up the screen.

## Where things are

| Path               | Holds                                                                         |
| ------------------ | ----------------------------------------------------------------------------- |
| `src/main.rs`      | The command line, and the start of the window                                 |
| `src/app.rs`       | `Mako`, the state of the window, and what its keys do                         |
| `src/screens/`     | Overview, Lookup, the page of a host with its docs, Servers, Options and Help |
| `src/markdown.rs`  | The view of the notes                                                         |
| `src/long_page.rs` | A page that draws only the rows in view                                       |
| `src/updates.rs`   | The daily check for a new version of Mako, and its install                    |
| `src/chart.rs`     | The graphs                                                                    |
| `src/chrome.rs`    | The title bar and its buttons                                                 |
| `src/palette.rs`   | The colors in dark and light mode                                             |
| `src/ui.rs`        | The design system: sizes, corners, gaps and the shadow                        |
| `src/format.rs`    | How numbers read, such as rates, sizes and temperatures                       |
| `src/tests/`       | Tests that open a window and use it as a person does                          |
| `assets/`          | The font and icons                                                            |

The window comes from [gpui], through `gpui-kit`. The tests that open one do not run on macOS, where gpui opens windows
only from the main thread.

To save pictures of the screens, set `MAKO_SCREENSHOTS` to a folder and run the tests.

[gpui]: https://www.gpui.rs
