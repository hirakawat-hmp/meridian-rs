//! Pages of a report: text, shapes and tables at fixed places on 1280 x 720 pixels. The HTML
//! and the PowerPoint file both draw these, so that they show the same.

use serde::Serialize;

pub const WIDTH: f64 = 1280.0;
pub const HEIGHT: f64 = 720.0;
/// Where the content of a page starts and ends.
pub const LEFT: f64 = 48.0;
pub const RIGHT: f64 = 1232.0;

pub type Point = (f64, f64);

/// By use. Red is for the one thing that a page says, and for what is wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Color {
    Ink,
    Sub,
    Mid,
    Pale,
    Red,
    Rose,
    Pink,
    Paper,
    Panel,
    Face,
    Band,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Serialize)]
pub struct Text {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub text: String,
    pub size: f64,
    pub color: Color,
    pub bold: bool,
    pub align: Align,
    pub line_height: f64,
    pub title: bool,
    /// By the estimate. Another font must not break a short label in two.
    pub one_line: bool,
}

pub fn text(x: f64, y: f64, w: f64, text: impl Into<String>) -> Text {
    let text = text.into();
    let (color, align) = (Color::Ink, Align::Left);
    Text {
        x,
        y,
        w,
        text,
        size: 15.0,
        color,
        bold: false,
        align,
        line_height: 1.5,
        title: false,
        one_line: false,
    }
}

impl Text {
    pub fn size(self, size: f64) -> Self {
        Text { size, ..self }
    }
    pub fn color(self, color: Color) -> Self {
        Text { color, ..self }
    }
    pub fn bold(self) -> Self {
        Text { bold: true, ..self }
    }
    pub fn center(self) -> Self {
        Text { align: Align::Center, ..self }
    }
    pub fn right(self) -> Self {
        Text { align: Align::Right, ..self }
    }
    /// Smaller and gray, for ticks and remarks.
    pub fn small(self) -> Self {
        self.size(13.0).color(Color::Sub)
    }
    /// Several lines of gray text.
    pub fn body(self) -> Self {
        Text { line_height: 1.65, ..self.color(Color::Sub) }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Table {
    pub x: f64,
    pub y: f64,
    pub widths: Vec<f64>,
    pub head: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub row_height: f64,
    pub size: f64,
    /// By column.
    pub right: Vec<bool>,
    /// The last row is a total.
    pub foot: bool,
    /// The first rows, which are about something wrong.
    pub n_red: usize,
}

pub const HEAD_HEIGHT: f64 = 32.0;
const CELL_GAP: f64 = 14.0;

impl Table {
    /// `columns` are the names, their widths and whether they hold numbers. Rows have the
    /// given height, or more if a cell needs it.
    pub fn new(x: f64, y: f64, columns: &[(&str, f64, bool)], rows: Vec<Vec<String>>) -> Self {
        Table {
            x,
            y,
            widths: columns.iter().map(|c| c.1).collect(),
            head: columns.iter().map(|c| c.0.to_string()).collect(),
            right: columns.iter().map(|c| c.2).collect(),
            rows,
            row_height: 0.0,
            size: 15.0,
            foot: false,
            n_red: 0,
        }
    }
    pub fn size(self, size: f64) -> Self {
        Table { size, ..self }
    }
    pub fn foot(self) -> Self {
        Table { foot: true, ..self }
    }
    pub fn red(self, n_red: usize) -> Self {
        Table { n_red, ..self }
    }

    /// One table per page: as many rows on each as fit into `height`, `usual` high unless
    /// they need more or have to be lower.
    pub fn pages(mut self, usual: f64, height: f64) -> Vec<Table> {
        let lines = |row: &Vec<String>| {
            let cells = row.iter().zip(&self.widths);
            cells.map(|(cell, w)| lines(cell, self.size, w - CELL_GAP)).max().unwrap_or(1)
        };
        let least = self.rows.iter().map(lines).max().unwrap_or(1) as f64 * self.size * 1.4 + 8.0;
        let room = height - HEAD_HEIGHT;
        let n = (room / least).floor().max(1.0) as usize;
        self.row_height = usual.min(room / self.rows.len().clamp(1, n) as f64).max(least);
        if self.rows.len() <= n {
            return vec![self];
        }
        let foot = self.foot.then(|| self.rows.pop()).flatten();
        let mut red = self.n_red;
        let mut pages = vec![];
        for rows in self.rows.chunks(n) {
            let n_red = red.min(rows.len());
            red -= n_red;
            pages.push(Table { rows: rows.to_vec(), foot: false, n_red, ..self.clone() });
        }
        if let Some(foot) = foot {
            let last = pages.last_mut().expect("more rows than fit on a page");
            last.foot = true;
            if last.rows.len() == n {
                let moved = last.rows.pop().expect("n is at least 1");
                last.foot = false;
                let n_red = 0;
                pages.push(Table { rows: vec![moved, foot], foot: true, n_red, ..self });
            } else {
                last.rows.push(foot);
            }
        }
        pages
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "is", rename_all = "snake_case")]
pub enum Item {
    Text(Text),
    Shape { points: Vec<Point>, color: Color, opacity: f64 },
    Line { points: Vec<Point>, color: Color, width: f64, dashed: bool, arrow: bool },
    Table(Table),
}

impl From<Text> for Item {
    fn from(text: Text) -> Self {
        Item::Text(Text { one_line: lines(&text.text, text.size, text.w) == 1, ..text })
    }
}

impl From<Table> for Item {
    fn from(table: Table) -> Self {
        Item::Table(table)
    }
}

/// A line chart that PowerPoint draws itself, with its numbers in a sheet.
#[derive(Debug, Clone)]
pub struct Chart {
    /// The items that it stands for.
    pub items: std::ops::Range<usize>,
    /// Left, top, width and height.
    pub place: [f64; 4],
    pub name: String,
    pub dates: Vec<String>,
    /// Name, color, line width and values.
    pub series: Vec<(String, Color, f64, Vec<f64>)>,
    pub max: f64,
    pub step: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Page {
    pub tab: &'static str,
    /// Tells the pages of a tab apart. Empty if there is one alone.
    pub view: String,
    pub title: String,
    pub items: Vec<Item>,
    #[serde(skip)]
    pub chart: Option<Chart>,
}

impl Page {
    pub fn new(tab: &'static str, view: impl Into<String>, title: String, lead: String) -> Self {
        let mut page = Page { tab, view: view.into(), title, items: vec![], chart: None };
        // The buttons of the views are to the right of the title.
        let w = if page.view.is_empty() { RIGHT - LEFT } else { 920.0 };
        let title = text(LEFT, 34.0, w, &page.title).size(28.0).bold();
        page.add(Text { title: true, line_height: 1.35, ..title });
        page.add(text(LEFT, 82.0, 1120.0, lead).size(16.0).color(Color::Sub));
        page
    }
    pub fn add(&mut self, item: impl Into<Item>) {
        self.items.push(item.into());
    }
    pub fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, color: Color) {
        self.shape(vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)], color, 1.0);
    }
    pub fn shape(&mut self, points: Vec<Point>, color: Color, opacity: f64) {
        self.items.push(Item::Shape { points, color, opacity });
    }
    pub fn line(&mut self, points: Vec<Point>, color: Color, width: f64) {
        self.items.push(Item::Line { points, color, width, dashed: false, arrow: false });
    }
    pub fn dashes(&mut self, points: Vec<Point>, color: Color, width: f64) {
        self.items.push(Item::Line { points, color, width, dashed: true, arrow: false });
    }
    pub fn arrow(&mut self, from: Point, to: Point, color: Color, width: f64) {
        self.items.push(Item::Line { points: vec![from, to], color, width, dashed: false, arrow: true });
    }
    pub fn note(&mut self, note: impl Into<String>) {
        let note = note.into();
        if !note.is_empty() {
            self.add(Text { line_height: 1.45, ..text(LEFT, 646.0, RIGHT - LEFT, note).small() });
        }
    }
    /// A band from the lower to the upper bound with a line at the mean.
    pub fn band(&mut self, [low, mean, high]: [f64; 3], y: f64, h: f64, color: Color, band: Color) {
        self.rect(low, y, high - low, h, band);
        self.rect(mean - 2.0, y - 5.0, 4.0, h + 10.0, color);
    }
    /// Headings with a text below each, under a line each.
    pub fn points(&mut self, x: f64, y: f64, w: f64, step: f64, points: &[(String, String)]) {
        for (i, (head, body)) in points.iter().enumerate() {
            let y = y + step * i as f64;
            self.line(vec![(x, y), (x + w, y)], if i == 0 { Color::Ink } else { Color::Pale }, 1.0);
            self.add(text(x, y + 10.0, w, head).size(16.0).bold());
            let below = 14.0 + 24.0 * lines(head, 16.0, w) as f64;
            self.add(text(x, y + below, w, body).body());
        }
    }
}

/// Of a font with wide digits, so that what fits by this fits in all of them.
pub fn text_width(text: &str, size: f64) -> f64 {
    let em = |c: char| match c {
        ' ' | '.' | ',' | ':' | ';' | '\'' | '|' | '(' | ')' | '/' | '-' | 'i' | 'l' | 'j' | 't' | 'f' => {
            0.38
        }
        'm' | 'w' | 'M' | 'W' | '%' | '@' => 0.92,
        c if c.is_ascii_uppercase() => 0.72,
        c if c.is_ascii_digit() => 0.68,
        c if c.is_ascii() => 0.62,
        _ => 1.0,
    };
    text.chars().map(em).sum::<f64>() * size
}

/// How many lines the text takes. Lines may break anywhere.
pub fn lines(text: &str, size: f64, width: f64) -> usize {
    (text_width(text, size) / width).ceil().max(1.0) as usize
}

/// Cuts a name that is too long for its place, in the middle: names of a kind often differ
/// at the end alone.
pub fn fit(name: &str, size: f64, width: f64) -> String {
    if text_width(name, size) <= width {
        return name.to_string();
    }
    let chars: Vec<char> = name.chars().collect();
    let short = |n: usize| {
        let (head, tail) = (n.div_ceil(2), n / 2);
        chars[..head].iter().chain(&['…']).chain(&chars[chars.len() - tail..]).collect::<String>()
    };
    (0..chars.len()).rev().map(short).find(|s| text_width(s, size) <= width).unwrap_or_else(|| "…".into())
}

/// Round values from 0 up to `max`, at most 6 steps.
pub fn ticks(max: f64) -> Vec<f64> {
    if !(max > 0.0 && max.is_finite()) {
        return vec![0.0];
    }
    let power = 10f64.powf((max / 5.0).log10().floor());
    let step = [1.0, 2.0, 2.5, 5.0, 10.0].map(|s| s * power).into_iter().find(|s| max / s < 6.0);
    let step = step.unwrap_or(10.0 * power);
    // 6 times 0.1 is not 0.6.
    let round = |x: f64| format!("{x:.10e}").parse().unwrap_or(x);
    (0..=(max / step) as usize).map(|i| round(i as f64 * step)).collect()
}

/// For the debug build that the tests run: nothing leaves the page, titles take one line, and tables end above the remark.
#[cfg(debug_assertions)]
pub fn check(pages: &[Page]) {
    for page in pages {
        let at = format!("{} {}: {}", page.tab, page.view, page.title);
        for item in &page.items {
            match item {
                Item::Text(t) => {
                    assert!(!t.text.contains("NaN") && !t.text.contains("inf"), "{at}: {}", t.text);
                    let n = lines(&t.text, t.size, t.w);
                    assert!(!t.title || n == 1, "{at}");
                    let bottom = t.y + n as f64 * t.size * t.line_height;
                    assert!(t.x >= 0.0 && t.x + t.w <= WIDTH + 1.0, "{at}: {} {}", t.x, t.text);
                    assert!(t.y >= 0.0 && bottom <= 692.0, "{at}: {bottom} {}", t.text);
                }
                Item::Shape { points, .. } | Item::Line { points, .. } => {
                    let inside = |p: &Point| (0.0..=WIDTH).contains(&p.0) && (0.0..=HEIGHT).contains(&p.1);
                    assert!(points.iter().all(inside), "{at}: {points:?}");
                }
                Item::Table(t) => {
                    let bottom = t.y + HEAD_HEIGHT + t.row_height * t.rows.len() as f64;
                    assert!(bottom <= 647.0, "{at}: {bottom}");
                    assert!(t.x + t.widths.iter().sum::<f64>() <= RIGHT + 1.0, "{at}");
                    assert!(t.rows.iter().all(|r| r.len() == t.head.len()), "{at}");
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_tables_continue_on_the_next_page() {
        let rows = |n: usize| (0..n).map(|i| vec![i.to_string()]).collect::<Vec<_>>();
        let table = |n| Table::new(0.0, 0.0, &[("", 200.0, false)], rows(n)).foot().red(2);
        let one = table(5).pages(40.0, 332.0);
        assert_eq!((one.len(), one[0].row_height), (1, 40.0));
        for n in 11..40 {
            let pages = table(n).pages(40.0, 332.0);
            let all: Vec<_> = pages.iter().flat_map(|p| p.rows.clone()).collect();
            assert_eq!(all, rows(n));
            assert!(pages.iter().all(|p| HEAD_HEIGHT + p.row_height * p.rows.len() as f64 <= 332.1));
            // A total never stands alone.
            assert!(pages.last().unwrap().foot && pages.last().unwrap().rows.len() > 1);
            assert_eq!(pages.iter().map(|p| p.n_red).sum::<usize>(), 2);
        }
    }

    #[test]
    fn axes_and_names() {
        assert_eq!(ticks(3.4), [0.0, 1.0, 2.0, 3.0]);
        assert_eq!(ticks(0.65), [0.0, 0.2, 0.4, 0.6]);
        assert_eq!(ticks(12.5e6).last(), Some(&12.5e6));
        assert_eq!(ticks(f64::NAN), [0.0]);
        assert_eq!(fit("認知動画", 15.0, 60.0), "認知動画");
        assert_eq!(fit("media_partner_07", 15.0, 80.0), "med…_07");
    }
}
