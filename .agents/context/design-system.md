# Design system

Mako has one look. Its values stand in one place, so that a new look changes them there and no screen.

- The colors are in `Palette`, in `crates/desktop/src/palette.rs`.
- The sizes, corners, gaps and the shadow are in `crates/desktop/src/ui.rs` and `ui/`. Nothing in there knows `Mako`, a
  screen or a host.
- The font is in `crates/desktop/src/fonts.rs`, as `TEXT_FONT`.

**A screen sets no border, corner, shadow or text size itself.** It puts parts together and gives them gaps. When a part
looks wrong on one screen, change the part.

`mise run lint` holds you to that. `crates/desktop/clippy.toml` names each method of gpui that sets one of the four, and
Clippy fails where a file outside `ui` calls it. When the lint stops you, take a part or add one.

- An exception needs `#[expect(clippy::disallowed_methods, reason = "..")]` on the smallest item that holds it. `ui.rs`
  has one for all parts. The only other one, in `tests/icons.rs`, measures signs beside text of a known size.
- The lint does not see most tests on macOS, since they do not build there.
- When an update of gpui adds such a method, add it to `clippy.toml`.

## Colors

| Color        | For                                                            |
| ------------ | -------------------------------------------------------------- |
| `ground`     | The page                                                       |
| `panel`      | A section, and a layer that floats                             |
| `wash`       | A row under the pointer or picked, the open tab, a count       |
| `soft()`     | What fills a button or a group of choices. It is `text` at 10% |
| `line`       | The edge of a field                                            |
| `grid`       | Lines between rows, lines of a graph, the empty part of a bar  |
| `shadow`     | The color to give to `ui::shadow::soft`                        |
| `text`       | Normal text                                                    |
| `strong`     | Titles, names, and the edge of what has the keyboard           |
| `muted`      | Hints, labels, and what is off                                 |
| `accent`     | The chosen button, bars                                        |
| `on_accent`  | Text on `accent`                                               |
| `accent_ink` | Links, the open tab, icons                                     |
| `good`       | Live, connected                                                |
| `warn`       | What needs a look, and changes not saved                       |
| `bad`        | Failures                                                       |
| `gem(..)`    | The color of a host                                            |

A theme file can change each of these but `soft()`, which follows `text`. Write no color as a number.

In Mako Light, `muted`, `accent_ink`, `good`, `warn` and `bad` have less than 4.5 to 1 on `soft()` over `ground`. Put
such text on `panel` or `wash`, or use `text`.

## Values

Text grows with the text size of the user, and all else here stays as it is.

A screen gives its text a size by what the text is for, with the trait `ui::TextRole`:

| Call                   | Size | For                                                                                  |
| ---------------------- | ---- | ------------------------------------------------------------------------------------ |
| `.text_figure()`       | 20.8 | A number that stands out                                                             |
| `.text_brand()`        | 19.2 | The name "Mako" in the header, and nothing else                                      |
| `.text_normal()`       | 16   | Normal text                                                                          |
| `.text_button()`       | 15.2 | The name of a button, a tab or a choice                                              |
| `.text_code()`         | 15   | Code in a block of its own                                                           |
| `.text_hint()`         | 14.4 | A hint, a label or a line that explains                                              |
| `.text_badge()`        | 13.6 | A badge, a count or the scale of a graph                                             |
| `.text_heading(level)` | 22.4 | A heading in a text that somebody wrote, down to 16.8 for the fourth level and below |

Gaps are for everyone:

| Call                     | Size | For                                           |
| ------------------------ | ---- | --------------------------------------------- |
| `.gap(ui::gap::SECTION)` | 24   | Between two sections                          |
| `.px(ui::gap::EDGE)`     | 20   | From the sides of a box to its content        |
| `.gap(ui::gap::GROUP)`   | 16   | Between groups of one section                 |
| `.gap(ui::gap::ROW)`     | 12   | Between the parts of a row                    |
| `.gap(ui::gap::WORD)`    | 8    | Between an icon and its word, or two buttons  |
| `.gap(ui::gap::TIGHT)`   | 4    | Between lines or choices that belong together |

These are for the parts in `ui/` alone:

| Value                              | Size  | For                                                                    |
| ---------------------------------- | ----- | ---------------------------------------------------------------------- |
| `ui::text::PAGE_TITLE`             | 21.6  | The title of a page, in `section::page_title`                          |
| `ui::text::TITLE`                  | 15.6  | The title of a section, in `section::panel_title` and `section::title` |
| `ui::corner::SECTION`              | 28    | A section of a page                                                    |
| `ui::corner::FLOATING`             | 18    | A list, a hint or a window that opens                                  |
| `ui::corner::BOX`                  | 16    | A box or a field inside a section                                      |
| `ui::corner::BADGE`                | 12    | A badge, or a button of the window                                     |
| `ui::corner::FULL`                 | round | A button or a bar                                                      |
| `ui::shadow::soft(palette.shadow)` |       | A layer that floats, and nothing else                                  |

- `ui::scaled(size)` is a size of the design that grows with the text, for what is no text. It is for widths, heights
  and icons.
- `ui::text::strong(..)` makes text bold, such as a value beside its name.
- The content of every box and table starts and ends at `gap::EDGE`: icon, title, graph scale, cells.
- Titles are bold. The names of buttons are semibold.
- `palette.text_width(..)` gives a width that holds text. It grows with the text and allows for a wider font.

## Icons

An icon is a name, a size and a color: `icon(&ui::icon::CPU, ui::icon::LARGE, palette.accent_ink)`. With `None` as the
color it takes that of the text around it, also under the pointer.

- The sizes are `LARGE` (22) for the title of a panel or a page, `MEDIUM` (18) for a button or a mark beside a name, and
  `SMALL` (14) for a row of a table or a list. They grow with the text. A size in `px(..)` does not, and only the window
  buttons have one.
- `ui::icon::dot(size, palette.gem(..))` marks a host.
- A new icon is one path on a grid of 11 by 11, in the words of an SVG file. Its strokes are 1.1 wide with round ends
  and corners, and nothing is filled. Add it to the two lists in the tests, and look at the picture `icons-4` that
  `tests/icons.rs` saves.
- An approval is a shield: `APPROVED`, `NOT_APPROVED`, `LOST`, and `WAITING` while Mako asks or checks. `LOST` is in
  `warn` or `bad`, and the others are in `muted`.
- The pen stands for the words of a person, and for what they have not saved yet.

### In a line of text

`ui::signs("27.3.1 → 27.4.0")` is text in which each of these letters is a drawing: ← ↑ → ↓ ↗ ▲ ▶ ▼ ◀ ✎. It takes its
color and wraps as other text does. A drawing is 1.15 times as large as the text, and stands at the middle of its
capitals.

- **Never show one of these letters in any other way.** Few fonts have them. Give `ui::signs` each text that can hold
  one, also the text of a tooltip. What a screen reader says, a log and a file keep the letter.
- `▼` stands on a button that opens a list, on an open fold and on a column sorted from high to low. `▶` stands on a
  closed fold. `◀` and `▶` are steps back and on, and `▲` and `▼` move a row.
- `↗` follows the name of what opens outside Mako.
- `ui::signs::status(text, is_unsaved)` is the line beside a button that saves. A pen stands before "Not saved yet".
- `ui::signs::arrows(text, color)` is such a text on one line in a color. `ui::signs::parts(..)` is a line that breaks
  only between its parts, with room for numbers that change.
- Do not center such a text or put it at the right when it can wrap: its drawings would stand in the wrong place. No
  screen does so now. `signs::arrows`, which never wraps, can stand anywhere.

## Parts

Each that needs a color takes the palette last.

| Part                                         | For                                                                   |
| -------------------------------------------- | --------------------------------------------------------------------- |
| `section::panel`                             | A section of a page                                                   |
| `section::panel_header`                      | The head of a section, with a line under it                           |
| `section::panel_title`                       | The icon and the title in a head                                      |
| `section::title(text, ..)`                   | That title alone, such as the one of a form                           |
| `section::graph_header`                      | The head of a section whose graph begins right under it, with no line |
| `section::piece(Piece::Top, ..)`             | One part of a section whose rows are drawn one by one                 |
| `section::page_title(text, ..)`              | The title of a page, such as the name of a host                       |
| `section::boxed(edge, ..)`                   | A box inside a section, with an edge in this color                    |
| `section::dashed_box(palette)`               | The same box with a dashed edge, for how things stand or a first step |
| `section::well(palette)`                     | A box for code or a diagram, in the color of the page and no edge     |
| `section::handle(title, hint, ..)`           | The title or the icon that moves its whole box. You add the drag      |
| `section::top(part)`                         | Gives what fills the top of a box its round corners                   |
| `row::row(words, aside, ..)`                 | A row with words, and something at its right                          |
| `row::words(name, hint, ..)`                 | The name of a row with a hint under it, and what you add below        |
| `row::hint(words, ..)`                       | Smaller words that explain something, on a line of their own          |
| `row::lined(rows, ..)`                       | Rows with a line between them, and none under the last                |
| `row::heading(palette)`                      | The heading of the rows that follow in a long list, such as a day     |
| `row::opens(id, label, ..)`                  | A row that opens something. You give it the keyboard                  |
| `row::note(palette)`                         | A line of a list that is no row of it, between two dashed lines       |
| `row::ring(row, ..)`                         | Shows the keyboard on a row or a box that takes it                    |
| `row::held(part, ..)`                        | The same ring on a box while something inside it has the keyboard     |
| `table::head`, `row`, `last_row`, `cell`     | A table. `last_row` is for a row with a fill at the foot of a section |
| `empty::empty(id, title, body, ..)`          | What stands where there is nothing to list                            |
| `bar::bar(percent, ..)`, `bar::colored`      | A bar in `accent`, or in a color of its own                           |
| `bar::meter(name, percent, value, ..)`       | A name, a bar and a value on one row                                  |
| `notice::notice(id, tone, title, lines, ..)` | A box that says what is wrong. A screen reader reads it at once       |
| `notice::buttons(..)`                        | The buttons of a notice, its last child                               |
| `notice::waiting(id, text, ..)`              | A line about something that goes on by itself, with a dashed edge     |
| `notice::folded(title, link, ..)`            | How many things fall short, in one line, with a link that shows each  |
| `notice::reason(name, why, ..)`              | One of those: its name, and why                                       |
| `quote::yours(label, text, ..)`              | Words of the user, with a thick rule at the left and a pen            |
| `quote::outside(label, text, ..)`            | Words that came from outside Mako, with a double rule                 |
| `quote::under(palette)`                      | What belongs to the line above it, with a thin rule                   |
| `quote::rule(palette)`                       | The rule at the left of a quote in a text that somebody wrote         |
| `notice::words(tone, title, ..)`             | The words of a notice that is a row of a section                      |
| `notice::command(text, ..)`                  | Something to type in a terminal                                       |
| `notice::strip(tone, title, lines, ..)`      | A notice under the header. You add its button, role and spoken words  |
| `notice::banner(palette)`                    | The box under the header that tells of an update                      |
| `notice::bar(palette)`                       | The box under the header with the button that saves a page            |
| `code(id, code, window, ..)`                 | A large code to compare, from `crate::ui` itself. No group breaks     |
| `field::field(id, name, input, ..)`          | A field of a form: its name, the input, what is wrong and a hint      |
| `field::named(name, ..)`                     | A name above something else, such as a group of choices               |
| `field::text_input(input, label, ..)`        | A field of one line, also one that searches                           |
| `field::text_area(input, label, height, ..)` | A field of many lines                                                 |
| `field::status(id, text, is_unsaved, color)` | What a form says beside its buttons, with a pen when it is not saved  |
| `field::frame(input, ..)`                    | The same frame for an input that the kit does not draw                |
| `field::picker(id, label, picked, ..)`       | The button that opens a list, with what is picked                     |
| `graph::graph(id, lines, look, area, ..)`    | A graph as wide as its box. You give it a height                      |
| `graph::times(labels, ..)`                   | The times under a graph, for one that has them                        |
| `graph::moment(time, ..)`                    | The time at the top of the box at the pointer                         |
| `graph::key(color, ..)`                      | The dot before a name in that box, dashed when there is no reading    |
| `graph::mark(color, is_nearest, ..)`         | The dot on a line at the pointer                                      |
| `edge::bar(is_flat, color)`                  | The bar that shows in an edge that somebody can drag                  |
| `edge::chip(id, size, color, ..)`            | The size that such an edge gives while it changes                     |
| `edge::ring(edge, ..)`                       | Shows the keyboard on such an edge                                    |

- A field shows the keyboard with a ring by itself. `.wrong(true)` colors its edge, and the words go to `field::field`,
  which draws them under the input. The ids of its lines are `<id>-error` and `<id>-hint`.
- `Tone::Ask` is for a notice that asks something where nothing is wrong. Its edge has the color `accent`.
- What belongs to a row and needs its full width is one more child of the row, with `.w_full()`.
- A field in a row gets a width and `flex_auto`, so that it takes a line of its own when it does not fit.
- `field::ring(color)` is the ring of a field, for a box that takes the keyboard without an input.
- For a secret, use `secret_input` of `secret_field.rs`. It has the same frame.

**gpui cuts to a rectangle, not to round corners.** What fills a section to its edge shows outside the corners. So:

- A table that scrolls sideways at the foot of a section is an `Across` with `.foot()`.
- A row that gets a fill and can be the last of a section is a `last_row` there.
- A list that is drawn in pieces ends with `Piece::Foot`, which is as tall as the corners.
- Tabs at the top of a section stand `gap::WORD` from its edges.
- A graph at the foot of a section gets the color behind the section as `corners` in its `Look`.

### Graphs

A `Line` in `crates/desktop/src/chart.rs` holds the readings of one line, and a `Look` says what else the graph shows.

- **Lines:** 2 pixels wide, in the color you give. `.wide(3.0)` and `.faded(0.5)` set the width and the strength,
  `.dashed()` is for a second line, and `.filled()` asks for a fill of 18% under it. A line lies over those before it.
- **Scale:** `values` are the values to show, each with its share of the height. They stand on the graph, each under its
  line of the grid, so leave out the lowest one. Say the whole scale to screen readers in a child of the graph.
- **Pointer:** `pointer` is where the line at the pointer is, as a share of the width. Any graph can give it.
- **Slide:** `slide` is how far the lines moved to the left since the last readings. `slide.rs` counts it and asks for
  the frames. An `Area` keeps the built lines, so another frame only moves them. Place a dot with `Slide::spot`.
- In a part with room at its sides, the graph takes `.mx(-ui::gap::EDGE)` to reach the edges of its box.
- A graph with a head takes `section::graph_header`, and no margin between the two: its own top line parts them. What
  stands under it has room at its sides, and the graph has none.
- Whether a line gets its fill is decided in `chart` alone. No screen decides it. With "Area overlay" off,
  `chart::shade` takes the fill from every line, also from those with `.filled()`.

### Texts and diagrams

- `markdown.rs` draws every text that somebody wrote: notes, "What's New" and the notes of an update. Give its `View` no
  size and no line height.
- Mako lays a diagram out at 16 pixels in the font for text, and measures each label in its own weight and size.
- Mermaid has colors of its own for each part. `diagram.rs` and `diagram/paint.rs` swap them for those of the theme by
  what the part is for. A color that the author wrote stays.

### Tabs

| Part                                        | For                                                                   |
| ------------------------------------------- | --------------------------------------------------------------------- |
| `tabs::Tabs`, with its `row(..)`            | The parts of a page. It looks like `choices` and holds which is open  |
| `tabs::pills(id, label, pills)`             | The tabs at the top of a box, `gap::WORD` from its edges              |
| `tabs::pill(id, tab, icon, state, ..)`      | One of them. The open one has `wash`                                  |
| `tabs::landing(is_after, palette)`          | The half of a pill that takes a dragged tab, with a mark at its edge  |
| `tabs::moving(sign, name, palette)`         | What the pointer shows of a dragged tab or panel. You set the font    |
| `tabs::page(name, is_open, palette)`        | The name of a page in the header. You set the room at its sides       |
| `tabs::Tab`                                 | The name of a tab, its count and its mark, for the eye and the ear    |
| `tabs::next(key, all, chosen)`              | Where Left, Right, Home and End lead                                  |

- A `pill` shows its name, or its icon alone when `settings.graph_titles()` is off. It is 56 wide then, stands at the
  left and has its name in its tip.
- Tab stops once in each row, at the open tab. A click or a key that opens a tab gives it the keyboard.
- A screen with `pills` keeps a `FocusHandle` for each tab, and asks `tabs::next` before its own keys.
- Put the count and the mark in the `Tab`, never beside it, so that a screen reader says them too.

### Where a drag lands

| Part                                      | For                                                                          |
| ----------------------------------------- | ---------------------------------------------------------------------------- |
| `drop::zone::<D>(id, words, is_open, ..)` | A place that takes a dragged `D`, or that says in words why it does not      |
| `drop::in_view(places, page)`             | Lays the places over a part, as far as the page shows it                     |
| `drop::edge(palette)`                     | The dashed edge of a head that takes a drop too. The head needs `relative()` |
| `drop::cover(is_whole, palette)`          | What lies over a box while its places show, or over its foot alone           |

- Give `on_drop` only to a zone that is open. One that is not says "Row is full" or "It is here now".
- `places` and `only_place` in `screens/overview.rs` put the zones of a box together for Overview and for a host.

### What floats

| Part                                        | For                                                                      |
| ------------------------------------------- | ------------------------------------------------------------------------ |
| `menu::menu(id, button, focus, corner, ..)` | A button, and the list that hangs from a corner of it while there is one |
| `menu::list(id, palette)`                   | The box of that list. It takes the rows, and a field that narrows them   |
| `menu::row(id, label, Row {..}, ..)`        | A row that somebody can pick                                             |
| `menu::note(text, palette)`                 | What stands in a list without rows                                       |
| `question::question(id, tone, title, ..)`   | A question in the page. Its last child is `notice::buttons`              |
| `question::Asking`                          | Gives the keyboard to the safe answer, and back when the question ends   |
| `tooltip(text, palette)`                    | A hint, for `.tooltip(..)`. It draws arrows as `ui::signs` does          |
| `layer::surface(palette)`                   | The look of a layer: its fill, edge, corners and shadow                  |
| `layer::by(corner, priority, build)`        | A layer beside a part, which never leaves the window                     |
| `layer::shade()`                            | What covers the page behind a layer as large as the window               |
| `scroll::upright(id, list, handle)`         | A list with its scroll bar, from `scroll.rs`                             |

- `menu` closes the list on a press elsewhere, on Esc and on a Tab that leaves it. Esc closes the list alone and gives
  the keyboard to the button. Do the same when somebody picks a row.
- The button and its `menu` share one `FocusHandle`, made with `.tab_index(0).tab_stop(true)`. Without those two, Tab
  passes the button by.
- Call `.test_support()` before `.track_focus(..)`, or a test cannot see which part has the keyboard.

### What can be pressed

Take these, and the badge and the count, from `crate::ui` itself. Each one shows the keyboard with a ring in `strong`
that follows its corners and moves nothing, and a click on it leaves the focus where it was.

| Part                                     | For                                                                 |
| ---------------------------------------- | ------------------------------------------------------------------- |
| `button(id, label, palette)`             | A button. `label` is what a screen reader says, and you add a child |
| `main_button(..)`                        | The one that does what the page or the form is for                  |
| `button_of(kind, ..)`                    | One whose `Kind` changes. `Kind::Sure` asks for the second press    |
| `marked(button, palette)`                | A button that is switched on, or that somebody should see           |
| `dashed(part, edge)`                     | A plain button for what happens once, or a badge or mark for less   |
| `line_toggle(id, label, is_on, ..)`      | A toggle as low as its line, such as an app in a list               |
| `round_button(..)`, `dot_button(..)`     | A button with one icon or sign, or with the mark of a host          |
| `card(id, label, palette)`               | A large button that says more than its name, as tall as its content |
| `wrapping(button, name, scale)`          | Gives a button a name that goes on a second line when it is long    |
| `outer_ring(palette)`                    | The ring for a button whose own edge says something else            |
| `choices(all, is_off, palette)`          | A group of which one is in force. It draws the frame and wraps      |
| `choice(id, label, is_chosen, palette)`  | One in that group. It shows its label                               |
| `check_box(id, label, is_ticked, ..)`    | A box to tick. You add the words after the box                      |
| `tick(is_ticked, edge, palette)`         | That box alone, for a list that nobody can tick here                |
| `link(..)`, `link_button(..)`            | Underlined words as tall as a button, and one that you fill         |
| `text_link(id, text, palette)`           | A link as tall as the text around it                                |
| `dead_link(id, text, palette)`           | Words that look like one and lead nowhere, with a dashed line       |
| `open_page(url, cx)`                     | Opens a page in the browser. Tests see it in `ui::link::Opened`     |
| `badge(text, (edge, ink))`               | The state of something, in a word or two                            |
| `count(text, palette)`                   | How many there are of what a title names, or a name on a fill       |
| `limited(text, palette)`                 | Small words for what has a limit, with a dashed line under them     |
| `lit(words, is_lit, palette)`            | Words that stand out for a moment when they change                  |
| `mark(sign, (edge, ink))`                | One sign in a circle, for the kind of a row                         |
| `tag(text, palette)`                     | What sets a choice outside Mako. Put it under the hint of its row   |
| `swatches(colors, palette)`              | Small samples of colors side by side, such as those of a theme      |
| `window_button(part, icon, closes, ..)`  | The look of a window button. You set its size and its click         |
| `room(name)`                             | The empty room of a button that comes and goes and moves nothing    |
| `off(part, palette)`                     | The look of a part that is off. The pointer does nothing on it      |
| `old(part, palette)`                     | The look of a part whose values are old                             |

- The look of a button comes from its kind, never from `.bg(..)`: the color under the pointer would not fit. gpui also
  stops when a part gets a second `.hover(..)`.
- `off` does not stop the keyboard. Give the part no click, and say `a11y_disabled`.
- `Kind::Bare` is for what does not show now, such as a hidden panel. It has no fill, and a line goes through its name.
- Use one main button for each form or question. A button that stands on every row is never a main one: use `marked`.

## When to add one

- **A part:** when two screens draw the same thing, or when one screen needs a border, a corner, a shadow or a text
  size. It goes in a file of its own in `ui/`. It takes the palette and its content, and no `Mako`.
- **A value:** only when the design names a new role. A number that one part needs stays inside that part.
- A value that nothing uses yet stands under `expect(dead_code)`. When the last one of a file has a use, the compiler
  asks you to delete that line.
