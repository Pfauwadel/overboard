//! Reads and writes .overboard files: JSON, element coordinates in board units. The format is the one of the
//! .NET version of Overboard: each reads the other's boards.
//!
//! Stroke points are flat arrays: x, y, pressure triples for pen strokes, x, y pairs otherwise.

use std::fs;
use std::io;
use std::path::Path;

use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::geom::{Matrix, Point, Rect, Vector, pt};
use crate::ink::element::{Element, ElementRef, Kind, ShapeKind};
use crate::ink::stroke::{InkPoint, Stroke};
use crate::paint::{Color, Picture, WHOLE};

pub const EXTENSION: &str = "overboard";
const FORMAT: &str = "overboard";
/// Version 2 adds element transforms and picture cropping; boards without them are still written as version 1.
const VERSION: u32 = 2;

/// Everything a board file holds.
#[derive(Clone)]
pub struct BoardContent {
    pub elements: Vec<ElementRef>,
    pub dark: bool,
    pub grid: bool,
    pub offset: Vector,
    pub zoom: f64,
}

/// Where the board being edited comes from: kept in the autosave only.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BoardSession {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub modified: bool,
}

pub fn is_board(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

/// Writes to a temporary file first, so a failure never leaves a truncated board.
pub fn write(path: &Path, content: &BoardContent, session: Option<BoardSession>) -> io::Result<()> {
    let elements: Vec<ElementDto> = content.elements.iter().map(to_dto).collect();
    // Earlier versions can still read boards that do not use what they lack.
    let needs_latest = |e: &ElementDto| e.transform.is_some() || matches!(e.kind, KindDto::Image { crop: Some(_), .. });
    let file = FileDto {
        format: FORMAT.into(),
        version: if elements.iter().any(needs_latest) { VERSION } else { 1 },
        background: if content.dark { "dark" } else { "light" }.into(),
        grid: content.grid,
        view: Some(ViewDto { x: round(content.offset.x, 2), y: round(content.offset.y, 2), zoom: round(content.zoom, 4) }),
        elements,
        session,
    };
    let bytes = serde_json::to_vec(&file)?;
    if let Some(folder) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(folder)?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    fs::write(&temporary, bytes)?;
    fs::rename(&temporary, path)
}

/// Reads a board. The error is a message to show.
pub fn read(path: &Path) -> Result<(BoardContent, Option<BoardSession>), String> {
    const DAMAGED: &str = "Ce fichier est endommagé ou n'est pas un tableau Overboard.";
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    // The header first: a later version may hold what this one cannot read.
    let header: HeaderDto = serde_json::from_slice(&bytes).map_err(|_| DAMAGED)?;
    if header.format != FORMAT {
        return Err("Ce fichier n'est pas un tableau Overboard.".into());
    }
    if header.version > VERSION {
        return Err("Ce tableau vient d'une version plus récente d'Overboard.".into());
    }
    let file: FileDto = serde_json::from_slice(&bytes).map_err(|_| DAMAGED)?;
    let view = file.view.unwrap_or_default();
    let elements = file.elements.into_iter().map(from_dto).collect::<Option<Vec<_>>>().ok_or(DAMAGED)?;
    let content = BoardContent {
        elements,
        dark: file.background == "dark",
        grid: file.grid,
        offset: pt(view.x.0, view.y.0),
        zoom: if view.zoom.0 > 0.0 { view.zoom.0 } else { 1.0 },
    };
    Ok((content, file.session))
}

fn to_dto(element: &ElementRef) -> ElementDto {
    let m = element.placement;
    let transform = (!m.is_identity()).then(|| {
        vec![round(m.m11, 6), round(m.m12, 6), round(m.m21, 6), round(m.m22, 6), round(m.m31, 2), round(m.m32, 2)]
    });
    let (kind, color) = match &element.kind {
        Kind::Stroke(s) => {
            let pressure = s.stroke.uses_pressure;
            let mut points = Vec::with_capacity(s.points().len() * 3);
            for p in s.points() {
                points.extend(pair(p.position()));
                if pressure {
                    points.push(round(p.pressure, 3));
                }
            }
            (KindDto::Stroke { size: round(s.stroke.size, 3), pressure, opacity: Number(s.opacity), points }, Some(s.stroke.color))
        }
        Kind::Shape(s) => {
            let shape = KindDto::Shape {
                kind: s.kind.into(),
                thickness: round(s.thickness, 3),
                start: pair(s.start),
                end: pair(s.end),
            };
            (shape, Some(s.color))
        }
        Kind::Text(t) => {
            let text = KindDto::Text { text: t.text.clone(), font_size: round(t.font_size, 3), origin: pair(t.origin) };
            (text, Some(t.color))
        }
        Kind::Image(i) => {
            let crop = (i.crop != WHOLE)
                .then(|| [i.crop.x, i.crop.y, i.crop.width, i.crop.height].map(|v| round(v, 6)).to_vec());
            let image = KindDto::Image {
                origin: pair(element.frame.position()),
                size: pair(pt(element.frame.width, element.frame.height)),
                crop,
                png: Base64(i.png().to_vec()),
            };
            (image, None)
        }
    };
    ElementDto { kind, color: color.map(|c| c.to_string()), transform }
}

/// None if the element does not make sense.
fn from_dto(dto: ElementDto) -> Option<ElementRef> {
    let placement = match dto.transform.as_deref() {
        None => Matrix::IDENTITY,
        Some(&[a, b, c, d, x, y]) => Matrix::new(a.0, b.0, c.0, d.0, x.0, y.0),
        Some(_) => return None,
    };
    let color = dto.color.as_deref().map(Color::parse);
    Some(match dto.kind {
        KindDto::Stroke { size, pressure, opacity, points } => {
            let point = |p: &[Number]| InkPoint { x: p[0].0, y: p[1].0, pressure: p.get(2).map_or(0.5, |p| p.0) };
            let points = points.chunks_exact(if pressure { 3 } else { 2 }).map(point).collect();
            Element::stroke(Stroke::from_points(color??, size.0, pressure, points), opacity.0, placement)
        }
        KindDto::Shape { kind, thickness, start, end } => {
            Element::shape(kind.into(), point(&start)?, point(&end)?, color??, thickness.0, placement)
        }
        KindDto::Text { text, font_size, origin } => Element::text(text, point(&origin)?, color??, font_size.0, placement),
        KindDto::Image { origin, size, crop, png } => {
            let (origin, size) = (point(&origin)?, point(&size)?);
            let crop = match crop.as_deref() {
                None => WHOLE,
                Some(&[x, y, width, height]) if width.0 > 0.0 && height.0 > 0.0 => Rect::new(x.0, y.0, width.0, height.0),
                Some(_) => return None,
            };
            let picture = Picture::decode(&png.0)?;
            Element::image_from_png(picture, png.0, Rect::new(origin.x, origin.y, size.x, size.y), crop, placement)
        }
    })
}

fn round(value: f64, digits: i32) -> Number {
    let k = 10f64.powi(digits);
    let rounded = (value * k).round() / k;
    // Very large values lose nothing by staying as they are.
    Number(if rounded.is_finite() { rounded } else { value })
}

fn pair(p: Point) -> Vec<Number> {
    vec![round(p.x, 2), round(p.y, 2)]
}

fn point(values: &[Number]) -> Option<Point> {
    if let [x, y] = values { Some(pt(x.0, y.0)) } else { None }
}

/// A number written without decimals when it has none, for smaller files.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
struct Number(f64);

impl Serialize for Number {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.0.fract() == 0.0 && self.0.abs() < 1e15 {
            serializer.serialize_i64(self.0 as i64)
        } else {
            serializer.serialize_f64(self.0)
        }
    }
}

struct Base64(Vec<u8>);

impl Serialize for Base64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&BASE64_STANDARD.encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for Base64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        BASE64_STANDARD.decode(text).map(Base64).map_err(serde::de::Error::custom)
    }
}

#[derive(Deserialize)]
#[serde(default)]
#[derive(Default)]
struct HeaderDto {
    format: String,
    version: u32,
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct FileDto {
    format: String,
    version: u32,
    background: String,
    grid: bool,
    view: Option<ViewDto>,
    elements: Vec<ElementDto>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session: Option<BoardSession>,
}

impl Default for FileDto {
    fn default() -> Self {
        FileDto {
            format: String::new(),
            version: 0,
            background: "light".into(),
            grid: true,
            view: None,
            elements: Vec::new(),
            session: None,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
struct ViewDto {
    x: Number,
    y: Number,
    zoom: Number,
}

impl Default for ViewDto {
    fn default() -> Self {
        ViewDto { x: Number(0.0), y: Number(0.0), zoom: Number(1.0) }
    }
}

#[derive(Serialize, Deserialize)]
struct ElementDto {
    #[serde(flatten)]
    kind: KindDto,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    color: Option<String>,
    /// Rotation and scale given to the element, as a matrix from its own coordinates to the board; none if absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transform: Option<Vec<Number>>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum KindDto {
    Stroke {
        #[serde(default)]
        size: Number,
        #[serde(default)]
        pressure: bool,
        #[serde(default = "one")]
        opacity: Number,
        #[serde(default)]
        points: Vec<Number>,
    },
    Shape {
        kind: ShapeKindDto,
        #[serde(default)]
        thickness: Number,
        start: Vec<Number>,
        end: Vec<Number>,
    },
    Text {
        #[serde(default)]
        text: String,
        font_size: Number,
        origin: Vec<Number>,
    },
    /// A picture: PNG bytes, written as base64. `crop` is the part shown, as fractions of its size.
    Image {
        origin: Vec<Number>,
        size: Vec<Number>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        crop: Option<Vec<Number>>,
        png: Base64,
    },
}

fn one() -> Number {
    Number(1.0)
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum ShapeKindDto {
    Line,
    Arrow,
    Rectangle,
    Ellipse,
}

impl From<ShapeKind> for ShapeKindDto {
    fn from(kind: ShapeKind) -> Self {
        match kind {
            ShapeKind::Line => ShapeKindDto::Line,
            ShapeKind::Arrow => ShapeKindDto::Arrow,
            ShapeKind::Rectangle => ShapeKindDto::Rectangle,
            ShapeKind::Ellipse => ShapeKindDto::Ellipse,
        }
    }
}

impl From<ShapeKindDto> for ShapeKind {
    fn from(kind: ShapeKindDto) -> Self {
        match kind {
            ShapeKindDto::Line => ShapeKind::Line,
            ShapeKindDto::Arrow => ShapeKind::Arrow,
            ShapeKindDto::Rectangle => ShapeKind::Rectangle,
            ShapeKindDto::Ellipse => ShapeKind::Ellipse,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ink::settings::INK;

    fn temporary(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("overboard-test-{}-{name}.overboard", std::process::id()))
    }

    fn content(elements: Vec<ElementRef>) -> BoardContent {
        BoardContent { elements, dark: true, grid: false, offset: pt(12.5, -3.0), zoom: 0.75 }
    }

    /// Exactly what the .NET version writes: compact, accents escaped, numbers without decimals when they have none.
    const FROM_DOTNET: &str = r##"{"format":"overboard","version":2,"background":"dark","grid":false,
        "view":{"x":10,"y":-20.5,"zoom":1.5},"elements":[
        {"type":"stroke","size":4,"pressure":false,"opacity":0.4,"points":[0,0,10,10.5,20,0],"color":"#e03131"},
        {"type":"stroke","size":4,"pressure":true,"opacity":1,"points":[0,0,0.5,10,10,0.75],"color":"#1e1e1e"},
        {"type":"shape","kind":"arrow","thickness":4,"start":[0,0],"end":[100,50],"color":"#1971c2"},
        {"type":"shape","kind":"rectangle","thickness":2,"start":[0,0],"end":[10,10],"color":"#80ffffff","transform":[0,1,-1,0,5,5]},
        {"type":"text","text":"\u00E9t\u00E9 \u0022fin\u0022","fontSize":22,"origin":[5,6],"color":"#ffffff"},
        {"type":"image","origin":[1,2],"size":[30,40],"crop":[0.25,0,0.5,1],
         "png":"iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="}],
        "session":{"path":"C:\\tableau.overboard","modified":true}}"##;

    #[test]
    fn reads_boards_of_the_dotnet_version() {
        let path = temporary("dotnet");
        fs::write(&path, FROM_DOTNET).unwrap();
        let (board, session) = read(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(board.dark && !board.grid);
        assert_eq!((board.offset, board.zoom), (pt(10.0, -20.5), 1.5));
        assert_eq!(session.unwrap(), BoardSession { path: Some("C:\\tableau.overboard".into()), modified: true });
        assert_eq!(board.elements.len(), 6);
        let Kind::Stroke(s) = &board.elements[1].kind else { panic!() };
        assert_eq!(s.points()[1], InkPoint { x: 10.0, y: 10.0, pressure: 0.75 });
        assert_eq!(board.elements[3].placement, Matrix::new(0.0, 1.0, -1.0, 0.0, 5.0, 5.0));
        assert_eq!(board.elements[4].as_text().unwrap().text, "été \"fin\"");
        let Kind::Image(i) = &board.elements[5].kind else { panic!() };
        assert_eq!(i.crop, Rect::new(0.25, 0.0, 0.5, 1.0));
    }

    #[test]
    fn what_is_written_is_read_back() {
        let path = temporary("cycle");
        fs::write(&path, FROM_DOTNET).unwrap();
        let (board, _) = read(&path).unwrap();
        write(&path, &board, None).unwrap();
        let first = fs::read_to_string(&path).unwrap();
        let (again, session) = read(&path).unwrap();
        write(&path, &again, None).unwrap();
        assert_eq!(first, fs::read_to_string(&path).unwrap());
        fs::remove_file(&path).unwrap();
        assert!(session.is_none());
        // The names the .NET version looks for.
        for part in [r#""type":"stroke""#, r#""fontSize":22"#, r#""kind":"arrow""#, r#""points":[0,0,10,10.5,20,0]"#, r#""version":2"#] {
            assert!(first.contains(part), "{part} in {first}");
        }
        assert!(!first.contains("null"));
    }

    #[test]
    fn plain_boards_stay_readable_by_the_first_version() {
        let path = temporary("first");
        let line = Element::shape(ShapeKind::Line, pt(0.0, 0.0), pt(9.0, 9.0), INK, 2.0, Matrix::IDENTITY);
        write(&path, &content(vec![line]), None).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(text.contains(r#""version":1"#));
    }

    #[test]
    fn explains_what_is_wrong() {
        let path = temporary("wrong");
        for (text, message) in [
            ("", "endommagé"),
            ("{}", "n'est pas un tableau"),
            (r#"{"format":"overboard","version":3,"elements":[{"type":"video"}]}"#, "plus récente"),
            (r#"{"format":"overboard","version":1,"elements":[{"type":"video"}]}"#, "endommagé"),
            (r##"{"format":"overboard","version":1,"elements":[{"type":"text","text":"a","fontSize":9,"origin":[1],"color":"#ffffff"}]}"##, "endommagé"),
        ] {
            fs::write(&path, text).unwrap();
            let error = read(&path).err().unwrap();
            assert!(error.contains(message), "{text}: {error}");
        }
        fs::remove_file(&path).unwrap();
    }
}
