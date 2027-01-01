use std::sync::Arc;

use gpui_kit::{
  Bounds, ContentMask, Font, FontStyle, FontWeight, LineCap, LineJoin, LineLayout, Path, PathBuilder, PathStyle,
  Pixels, Point, Rgba, Size, StrokeOptions, TextRun, Transform, Window, WindowTextSystem, point, px, rgb, size,
};
use merman::draw_list::{
  DrawBox, DrawClipWindow, DrawColor, DrawFontStyle, DrawGroup, DrawGroupTransform, DrawItem, DrawLineCap,
  DrawLineJoin, DrawLocalClip, DrawPaint, DrawPathCommand as Command, DrawRole, DrawStroke, DrawTextAnchor,
  DrawTextBaseline, DrawTextStyle,
};

use super::{Diagram, Error, Kind};
use crate::palette::{Palette, contrast, hex, mix};

type Area = Bounds<Pixels>;

pub struct Drawing {
  pub count: usize,
  pub description: Option<String>,
  pub ground: Rgba,
  pub kind: Kind,
  parts: Vec<Part>,
  scale: f32,
  pub size: Size<Pixels>,
  pub title: Option<String>,
}

impl Drawing {
  pub fn build(
    diagram: Diagram,
    palette: Palette,
    font: Font,
    scale: f32,
    system: &WindowTextSystem,
  ) -> Result<Self, Error> {
    let frame = area(diagram.bounds);
    if frame.size.width.max(frame.size.height) * scale > px(super::EXTENT) {
      return Err(Error::TooLarge);
    }
    let mut drawing = Self {
      count: diagram.groups.iter().map(|group| group.items.len()).sum(),
      description: diagram.description,
      ground: palette.ground,
      kind: diagram.kind,
      parts: Vec::new(),
      scale,
      size: frame.size.map(|n| n * scale),
      title: diagram.title,
    };
    for group in &diagram.groups {
      let mut painter = Painter::new(group, frame, palette, &font, system, &mut drawing.parts);
      for item in &group.items {
        painter.item(item)?;
      }
    }
    Ok(drawing)
  }

  pub fn fit(&self, limit: Size<Pixels>) -> f32 {
    (limit.width / self.size.width)
      .min(limit.height / self.size.height)
      .clamp(0., 1.)
  }

  pub fn paint(&self, origin: Point<Pixels>, scale: f32, window: &mut Window) {
    let scale = scale * self.scale;
    if !(scale > 0. && scale.is_finite()) {
      return;
    }
    let visible = window.content_mask().bounds;
    for part in &self.parts {
      let Some(bounds) = part.visible(origin, scale, visible) else {
        continue;
      };
      window.with_content_mask(
        Some(ContentMask {
          bounds,
        }),
        |window| match &part.ink {
          Ink::Shape(path) => window.paint_path(path.placed_at(origin, scale), part.color),
          Ink::Words(line, base) => {
            for run in &line.runs {
              for glyph in run.glyphs.iter() {
                let at = origin + (*base + glyph.position) * scale;
                let size = line.font_size * scale;
                let result = if glyph.is_emoji {
                  window.paint_emoji(at, run.font_id, glyph.id, size)
                } else {
                  window.paint_glyph(at, run.font_id, glyph.id, size, part.color.into())
                };
                if result.is_err() {
                  log::error!("Could not paint a diagram glyph");
                }
              }
            }
          }
        },
      );
    }
  }
}

enum Ink {
  Shape(Path),
  Words(Arc<LineLayout>, Point<Pixels>),
}

struct Painter<'a> {
  clip: Area,
  font: &'a Font,
  opacity: f32,
  palette: Palette,
  parts: &'a mut Vec<Part>,
  role: DrawRole,
  system: &'a WindowTextSystem,
  transform: Transform,
}

impl<'a> Painter<'a> {
  fn new(
    group: &DrawGroup,
    frame: Area,
    palette: Palette,
    font: &'a Font,
    system: &'a WindowTextSystem,
    parts: &'a mut Vec<Part>,
  ) -> Self {
    let effects = group.effects.as_ref();
    let mut transform = effects.and_then(|e| e.transform).map(matrix).unwrap_or_default();
    transform.m31 -= f32::from(frame.origin.x);
    transform.m32 -= f32::from(frame.origin.y);
    let mut clip = Bounds::new(Point::default(), frame.size);
    if let Some(bounds) = effects.and_then(|e| e.clip) {
      clip = clip.intersect(&mapped(area(bounds), transform));
    }
    Self {
      clip,
      font,
      opacity: effects.and_then(|e| e.opacity).unwrap_or(1.) as f32,
      palette,
      parts,
      role: group.role,
      system,
      transform,
    }
  }

  fn item(&mut self, item: &DrawItem) -> Result<(), Error> {
    let mut clips = vec![self.clip];
    let (commands, paint) = match item {
      DrawItem::Rect {
        bounds,
        radius,
        paint,
      } => (rounded(*bounds, [*radius; 2]), paint),
      DrawItem::Circle {
        center,
        radius,
        paint,
      } => (ellipse(*center, [*radius; 2]), paint),
      DrawItem::Ellipse {
        center,
        radii,
        paint,
      } => (ellipse(*center, *radii), paint),
      DrawItem::Polygon {
        points,
        paint,
      } => {
        let (first, rest) = points.split_first().ok_or(Error::Part)?;
        let mut commands = vec![Command::MoveTo {
          end: *first,
        }];
        commands.extend(rest.iter().map(|&end| Command::LineTo {
          end,
        }));
        commands.push(Command::Close);
        (commands, paint)
      }
      DrawItem::Path(path)
      | DrawItem::WindowedPath {
        path, ..
      } => {
        if path.start_marker.is_some() || path.end_marker.is_some() {
          return Err(Error::Part);
        }
        for local in &path.clips {
          let (bounds, transform, radius) = match local {
            DrawLocalClip::Rect {
              bounds,
              radius,
            } => (*bounds, self.transform, *radius),
            DrawLocalClip::TransformedRect {
              bounds,
              transform,
            } => (*bounds, matrix(*transform).then(&self.transform), 0.),
          };
          let mask = mapped(area(bounds), transform);
          clips = intersections(&clips, mask);
          if radius > 0. {
            let r = px(radius as f32).min(mask.size.width / 2.).min(mask.size.height / 2.);
            for (x, y) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
              let center = point(
                if x < 0. { mask.left() + r } else { mask.right() - r },
                if y < 0. { mask.top() + r } else { mask.bottom() - r },
              );
              for i in 0..16 {
                let dy = (i as f32 + 0.5) / 16.;
                let dx = (1. - dy * dy).sqrt();
                let a = center + point(r * (dx * x), r * (y * i as f32 / 16.));
                let b = center + point(r * x, r * (y * (i + 1) as f32 / 16.));
                subtract(&mut clips, Bounds::from_corners(a.min(&b), a.max(&b)))?;
              }
            }
          }
        }
        if let DrawItem::WindowedPath {
          window, ..
        } = item
        {
          clip_window(&mut clips, window, self.transform)?;
        }
        (path.commands.clone(), &path.paint)
      }
      DrawItem::Text(t) => return self.words(&t.text, t.position, t.dy, t.anchor, t.baseline, &t.style),
      DrawItem::TextRuns(t) => {
        for run in &t.runs {
          self.words(&run.text, run.position, run.dy, t.anchor, t.baseline, &t.style)?;
        }
        return Ok(());
      }
    };
    self.shape(&commands, *paint, &clips)
  }

  /// Moves the title of a group up when the box of its content would hide the foot of it.
  fn lift_title(&mut self, content: Area) {
    let mut words = self.parts.iter_mut().rev();
    let Some((part, base)) = words.find_map(|part| match &mut part.ink {
      Ink::Shape(_) => None,
      Ink::Words(_, base) => Some((&mut part.bounds, base)),
    }) else {
      return;
    };
    if part.top() < content.top() && part.bottom() > content.top() && part.intersects(&content) {
      // The line around the content is 2 pixels wide.
      let lift = part.bottom() - content.top() + px(1.);
      base.y -= lift;
      part.origin.y -= lift;
    }
  }

  fn shape(&mut self, commands: &[Command], paint: DrawPaint, clips: &[Area]) -> Result<(), Error> {
    let p = self.palette;
    let edge = self.role == DrawRole::Edge;
    let fill = match self.role {
      DrawRole::Edge => p.muted,
      DrawRole::Note => p.wash,
      DrawRole::Activation => p.grid,
      DrawRole::Cluster | DrawRole::EdgeLabel => p.ground,
      _ => p.panel,
    };
    let stroke = if edge {
      p.muted
    } else if self.role == DrawRole::Note {
      p.accent
    } else {
      p.line
    };
    for (color, pen) in [(paint.fill, None), (paint.stroke.map(|s| s.color), paint.stroke)] {
      let Some(color) = color else { continue };
      let mut color = rgba(color);
      let own = matches!(
        hex(color),
        0xececff | 0x9370db | 0x333333 | 0xe8e8e8 | 0xffffde | 0xaaaa33 | 0x131300
      );
      if own {
        let alpha = color.a;
        color = match hex(color) {
          // The start and the end of a state diagram.
          0x333333 | 0x9370db if self.role == DrawRole::Node && pen.is_none() => p.muted,
          0x333333 if self.role == DrawRole::Node => p.muted,
          _ if pen.is_some() => stroke,
          // Also every second row of a table.
          0xffffde => p.ground,
          // The label of a loop or a choice. No other group has this fill.
          0xececff if self.role == DrawRole::Cluster => p.wash,
          _ => fill,
        };
        color.a = alpha;
      }
      color.a *= self.opacity;
      if color.a == 0. {
        continue;
      }
      let pen = pen.map(|mut s| {
        if own && s.width >= 1. {
          s.width = 2.;
        }
        s
      });
      let (path, bounds) = build(commands, pen, self.transform)?;
      if self.role == DrawRole::Cluster && pen.is_none() {
        self.lift_title(bounds);
      }
      for &clip in clips {
        if bounds.intersects(&clip) {
          self.parts.push(Part {
            bounds,
            clip,
            color,
            fill: pen.is_none(),
            ink: Ink::Shape(path.clone()),
          });
        }
      }
    }
    Ok(())
  }

  fn words(
    &mut self,
    text: &str,
    at: [f64; 2],
    dy: f64,
    anchor: DrawTextAnchor,
    baseline: DrawTextBaseline,
    style: &DrawTextStyle,
  ) -> Result<(), Error> {
    if text.contains('\n') {
      return Err(Error::Part);
    }
    let mut font = self.font.clone();
    font.weight = FontWeight(style.weight.unwrap_or(400) as f32);
    font.style = match style.style {
      DrawFontStyle::Normal => FontStyle::Normal,
      DrawFontStyle::Italic => FontStyle::Italic,
      DrawFontStyle::Oblique => FontStyle::Oblique,
    };
    let line = shape(self.system, text, font, style.size as f32 * self.transform.m22.abs());
    let mut base = map([at[0], at[1] + dy], self.transform);
    base.x -= match anchor {
      DrawTextAnchor::Start => px(0.),
      DrawTextAnchor::Middle => line.width / 2.,
      DrawTextAnchor::End => line.width,
    };
    base.y += match baseline {
      DrawTextBaseline::Alphabetic => px(0.),
      DrawTextBaseline::Central => (line.ascent - line.descent) / 2.,
      DrawTextBaseline::Middle => line.font_size * 0.3,
    };
    let bounds = Bounds::new(
      base - point(px(0.), line.ascent),
      size(line.width, line.ascent + line.descent),
    );
    let center = bounds.center();
    let behind = self
      .parts
      .iter()
      .filter(|part| part.fill && part.bounds.contains(&center) && part.clip.contains(&center))
      .fold(self.palette.ground, |under, part| mix(under, part.color, part.color.a));
    let mut ink = rgba(style.fill);
    if matches!(hex(ink), 0x000000 | 0x333333 | 0x131300) {
      let is_strong = matches!(self.role, DrawRole::Cluster | DrawRole::Note)
        || style.weight.unwrap_or_default() >= 600
        // The label of a frame.
        || hex(behind) == hex(self.palette.wash);
      ink = if is_strong {
        self.palette.strong
      } else {
        self.palette.text
      };
    }
    ink.a *= self.opacity;
    let color = readable(ink, self.palette.text, behind);
    self.parts.push(Part {
      bounds,
      clip: self.clip,
      color,
      fill: false,
      ink: Ink::Words(line, base),
    });
    Ok(())
  }
}

struct Part {
  bounds: Area,
  clip: Area,
  color: Rgba,
  fill: bool,
  ink: Ink,
}

impl Part {
  fn visible(&self, origin: Point<Pixels>, scale: f32, visible: Area) -> Option<Area> {
    let place = |b: Area| Bounds::new(origin + b.origin * scale, b.size.map(|v| v * scale));
    let clip = place(self.clip).intersect(&visible);
    (clip.size.width > px(0.) && clip.size.height > px(0.) && place(self.bounds).intersects(&clip)).then_some(clip)
  }
}

pub fn shape(system: &WindowTextSystem, text: &str, font: Font, size: f32) -> Arc<LineLayout> {
  let run = TextRun {
    background_color: None,
    color: gpui_kit::black(),
    font,
    len: text.len(),
    strikethrough: None,
    underline: None,
  };
  system.layout_line(text, px(size), &[run], None)
}

/// Two corners of a box that holds an arc. Its ends alone do not tell how far a half circle reaches to the side.
fn arc_room(from: [f64; 2], to: [f64; 2], [rx, ry]: [f64; 2], is_large: bool) -> [[f64; 2]; 2] {
  let is = |a: f64, b: f64| (a - b).abs() < 0.01;
  let [dx, dy] = [(to[0] - from[0]).abs(), (to[1] - from[1]).abs()];
  // A round corner stays between its ends.
  if !is_large && is(dx, rx) && is(dy, ry) {
    return [from, to];
  }
  let reach = rx.max(ry) * if is_large { 2. } else { 1. };
  let [x, y] = [(from[0] + to[0]) / 2., (from[1] + to[1]) / 2.];
  [[x - reach, y - reach], [x + reach, y + reach]]
}

fn area(b: DrawBox) -> Area {
  Bounds::new(pos([b.x, b.y]), size(px(b.width as f32), px(b.height as f32)))
}

fn build(commands: &[Command], pen: Option<DrawStroke>, transform: Transform) -> Result<(Path, Area), Error> {
  let mut builder = PathBuilder::fill();
  let mut pad = 0.;
  if let Some(stroke) = pen {
    pad = stroke.width as f32;
    builder = builder.with_style(PathStyle::Stroke(StrokeOptions {
      line_cap: match stroke.line_cap {
        DrawLineCap::Butt => LineCap::Butt,
        DrawLineCap::Round => LineCap::Round,
        DrawLineCap::Square => LineCap::Square,
      },
      line_join: match stroke.line_join {
        DrawLineJoin::Miter => LineJoin::Miter,
        DrawLineJoin::Bevel => LineJoin::Bevel,
        DrawLineJoin::Round => LineJoin::Round,
      },
      line_width: pad,
      ..Default::default()
    }));
    if let Some(dash) = stroke.dash {
      builder = builder.dash_array(&dash.map(|v| px(v as f32)));
    }
  }
  let mut lo = point(px(f32::MAX), px(f32::MAX));
  let mut hi = point(px(f32::MIN), px(f32::MIN));
  let mut track = |p| {
    let v = pos(p);
    lo = lo.min(&v);
    hi = hi.max(&v);
    v
  };
  let mut from = [0., 0.];
  for &command in commands {
    match command {
      Command::MoveTo {
        end,
      } => builder.move_to(track(end)),
      Command::LineTo {
        end,
      } => builder.line_to(track(end)),
      Command::QuadTo {
        end,
        control,
      } => builder.curve_to(track(end), track(control)),
      Command::CubicTo {
        end,
        control1,
        control2,
      } => builder.cubic_bezier_to(track(end), track(control1), track(control2)),
      Command::ArcTo {
        radii,
        x_axis_rotation_deg,
        large_arc,
        clockwise,
        end,
      } => {
        for corner in arc_room(from, end, radii, large_arc) {
          track(corner);
        }
        builder.arc_to(
          pos(radii),
          px(x_axis_rotation_deg as f32),
          large_arc,
          clockwise,
          track(end),
        );
      }
      Command::Close => builder.close(),
    }
    if let Command::MoveTo {
      end,
    }
    | Command::LineTo {
      end,
    }
    | Command::QuadTo {
      end, ..
    }
    | Command::CubicTo {
      end, ..
    }
    | Command::ArcTo {
      end, ..
    } = command
    {
      from = end;
    }
  }
  builder.transform(transform);
  let path = builder.build().map_err(|_| Error::Failed)?;
  Ok((path, mapped(Bounds::from_corners(lo, hi), transform).dilate(px(pad))))
}

fn clip_window(clips: &mut Vec<Area>, window: &DrawClipWindow, transform: Transform) -> Result<(), Error> {
  let rect = |a, b| mapped(Bounds::from_corners(pos(a), pos(b)), transform);
  *clips = intersections(clips, rect(window.frame.min, window.frame.max));
  for hole in &window.cutouts {
    subtract(clips, rect(hole.min, hole.max))?;
  }
  for hole in &window.circle_cutouts {
    let [x, y] = hole.center;
    let r = hole.radius;
    for i in -12..12 {
      let dy = (f64::from(i) + 0.5) / 12.;
      let dx = r * (1. - dy * dy).sqrt();
      subtract(
        clips,
        rect(
          [x - dx, y + r * f64::from(i) / 12.],
          [x + dx, y + r * f64::from(i + 1) / 12.],
        ),
      )?;
    }
  }
  Ok(())
}

fn ellipse([x, y]: [f64; 2], [rx, ry]: [f64; 2]) -> Vec<Command> {
  rounded(
    DrawBox {
      x: x - rx,
      y: y - ry,
      width: rx * 2.,
      height: ry * 2.,
    },
    [rx, ry],
  )
}

fn intersections(clips: &[Area], mask: Area) -> Vec<Area> {
  clips
    .iter()
    .filter(|c| c.intersects(&mask))
    .map(|c| c.intersect(&mask))
    .collect()
}

fn map([x, y]: [f64; 2], m: Transform) -> Point<Pixels> {
  let (x, y) = (x as f32, y as f32);
  point(px(x * m.m11 + y * m.m21 + m.m31), px(x * m.m12 + y * m.m22 + m.m32))
}

fn mapped(bounds: Area, m: Transform) -> Area {
  let [a, b, c, d] = [
    bounds.origin,
    bounds.top_right(),
    bounds.bottom_left(),
    bounds.bottom_right(),
  ]
  .map(|p| map([f32::from(p.x) as f64, f32::from(p.y) as f64], m));
  Bounds::from_corners(a.min(&b).min(&c).min(&d), a.max(&b).max(&c).max(&d))
}

fn matrix(t: DrawGroupTransform) -> Transform {
  let [[a, b], [c, d]] = t.columns;
  let [x, y] = t.translation;
  Transform::new(a as f32, b as f32, c as f32, d as f32, x as f32, y as f32)
}

fn pos([x, y]: [f64; 2]) -> Point<Pixels> {
  point(px(x as f32), px(y as f32))
}

fn readable(ink: Rgba, text: Rgba, behind: Rgba) -> Rgba {
  [ink, text, rgb(0), rgb(0xffffff)]
    .into_iter()
    .find(|c| contrast(mix(behind, *c, c.a), behind) >= 4.5)
    .unwrap_or(text)
}

fn rgba(c: DrawColor) -> Rgba {
  Rgba {
    a: c.alpha as f32,
    b: c.blue as f32 / 255.,
    g: c.green as f32 / 255.,
    r: c.red as f32 / 255.,
  }
}

fn rounded(b: DrawBox, [rx, ry]: [f64; 2]) -> Vec<Command> {
  let (l, t, r, d) = (b.x, b.y, b.x + b.width, b.y + b.height);
  let (x, y) = (rx.min(b.width / 2.), ry.min(b.height / 2.));
  let mut out = vec![Command::MoveTo {
    end: [l + x, t],
  }];
  for (to, end) in [
    ([r - x, t], [r, t + y]),
    ([r, d - y], [r - x, d]),
    ([l + x, d], [l, d - y]),
    ([l, t + y], [l + x, t]),
  ] {
    out.push(Command::LineTo {
      end: to,
    });
    if x > 0. && y > 0. {
      out.push(Command::ArcTo {
        radii: [x, y],
        x_axis_rotation_deg: 0.,
        large_arc: false,
        clockwise: true,
        end,
      });
    }
  }
  out.push(Command::Close);
  out
}

fn subtract(clips: &mut Vec<Area>, hole: Area) -> Result<(), Error> {
  let mut next = Vec::new();
  for clip in clips.drain(..) {
    if !clip.intersects(&hole) {
      next.push(clip);
      continue;
    }
    let cut = clip.intersect(&hole);
    let (l, r, t, b) = (clip.left(), clip.right(), clip.top(), clip.bottom());
    for (a, z) in [
      (point(l, t), point(r, cut.top())),
      (point(l, cut.bottom()), point(r, b)),
      (point(l, cut.top()), cut.bottom_left()),
      (cut.top_right(), point(r, cut.bottom())),
    ] {
      if a.x < z.x && a.y < z.y {
        next.push(Bounds::from_corners(a, z));
      }
    }
    if next.len() > 256 {
      return Err(Error::TooLarge);
    }
  }
  *clips = next;
  Ok(())
}

#[cfg(test)]
impl Drawing {
  /// The words that are wider than the smallest shape behind them, that a later shape hides, or that the edge of the
  /// diagram cuts.
  pub fn loose(&self) -> Vec<(Area, Area)> {
    let slack = px(0.5);
    let words = self.parts.iter().enumerate();
    let words = words.filter(|(_, part)| matches!(part.ink, Ink::Words(..)));
    let loose = words.filter_map(|(at, part)| {
      let mut later = self.parts[at..].iter().filter(|shape| shape.fill);
      if let Some(cover) = later.find(|shape| shape.bounds.intersects(&part.bounds)) {
        return Some((part.bounds, cover.bounds));
      }
      let center = part.bounds.center();
      let shapes = self.parts.iter().filter(|shape| shape.fill).map(|shape| shape.bounds);
      let behind = shapes
        .filter(|shape| shape.contains(&center))
        .reduce(|least, shape| {
          if shape.size.width < least.size.width {
            shape
          } else {
            least
          }
        })
        .unwrap_or(part.clip);
      let fits = |room: Area| part.bounds.left() >= room.left() - slack && part.bounds.right() <= room.right() + slack;
      (!fits(behind) || !fits(part.clip)).then_some((part.bounds, behind))
    });
    loose.collect()
  }

  /// The size of each line of words.
  pub fn sizes(&self) -> Vec<Pixels> {
    let sizes = self.parts.iter().filter_map(|part| match &part.ink {
      Ink::Shape(_) => None,
      Ink::Words(line, _) => Some(line.font_size),
    });
    sizes.collect()
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  fn diagram(source: &str) -> Diagram {
    let style = super::super::Style {
      fill: 0xffffff,
      font: "Figtree".into(),
      line: 0,
      size: 16.,
      text: 0,
    };
    super::super::read(
      source,
      &style,
      |s, _| Some(s.len() as f64 * 8.),
      merman::OperationControl::new(),
    )
    .unwrap()
  }

  fn ends(source: &str) -> usize {
    let d = diagram(source);
    let mut n = 0;
    for group in d.groups.iter().filter(|group| group.role == DrawRole::Edge) {
      for item in &group.items {
        if let DrawItem::Path(path)
        | DrawItem::WindowedPath {
          path, ..
        } = item
        {
          assert!(path.start_marker.is_none() && path.end_marker.is_none());
          build(&path.commands, path.paint.stroke, Transform::identity()).unwrap();
          n += 1;
        }
      }
    }
    n
  }

  mod arc_room {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_holds_the_sides_of_a_half_circle_and_no_more_than_a_round_corner() {
      let half = arc_room([10., 0.], [10., 12.], [6., 6.], false);
      assert_eq!(half, [[4., 0.], [16., 12.]]);
      let corner = arc_room([10., 0.], [14., 4.], [4., 4.], false);
      assert_eq!(corner, [[10., 0.], [14., 4.]]);
    }
  }

  mod build {
    use super::*;

    #[test]
    fn it_builds_each_class_line_end() {
      for arrow in ["<|--", "*--", "o--", "-->", "..>", "..|>", "--", ".."] {
        let count = ends(&format!("classDiagram\nA {arrow} B"));
        assert!(count >= if matches!(arrow, "--" | "..") { 1 } else { 2 }, "{arrow}");
      }
    }

    #[test]
    fn it_builds_each_er_line_end() {
      for arrow in ["||--||", "|o--o|", "}o--o{", "}|--|{"] {
        assert!(ends(&format!("erDiagram\nA {arrow} B : has")) >= 3, "{arrow}");
      }
    }

    #[test]
    fn it_refuses_a_bad_path_among_good_ones() {
      let paths = [1., f64::from(f32::MAX), 2.].map(|x| {
        vec![
          Command::MoveTo {
            end: [0., 0.],
          },
          Command::LineTo {
            end: [x, 1.],
          },
          Command::Close,
        ]
      });
      let result = paths
        .iter()
        .map(|p| build(p, None, Transform::scale(2., 2.)))
        .collect::<Result<Vec<_>, _>>();
      assert!(matches!(result, Err(Error::Failed)));
    }
  }

  mod part {
    use super::*;

    mod visible {
      use super::*;

      #[test]
      fn it_skips_parts_outside_the_scaled_view() {
        let bounds = Bounds::new(pos([10., 10.]), size(px(10.), px(10.)));
        let part = Part {
          bounds,
          clip: bounds,
          color: rgb(0),
          fill: true,
          ink: Ink::Shape(
            build(&ellipse([15., 15.], [5., 5.]), None, Transform::identity())
              .unwrap()
              .0,
          ),
        };
        for scale in [0.001, 0.5, 1.] {
          assert!(part.visible(bounds.origin * (1. - scale), scale, bounds).is_some());
          assert!(part.visible(pos([30., 30.]), scale, bounds).is_none());
        }
      }
    }
  }

  mod readable {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn it_checks_the_blended_fill_and_falls_back_to_a_readable_color() {
      let fill = mix(rgb(0xffffff), rgb(0), 0.5);
      let color = readable(fill, rgb(0x888888), fill);
      assert!(contrast(color, fill) >= 4.5);
      assert_eq!(readable(fill, rgb(0), fill), rgb(0));
      assert_eq!(readable(rgb(0xffff00), rgb(0xffffff), rgb(0)), rgb(0xffff00));
    }
  }
}
