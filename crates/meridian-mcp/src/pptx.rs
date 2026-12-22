//! Pages of a report as a PowerPoint file, in which every text, shape, table and chart can
//! be edited. Colors and fonts are those of the theme, so that another template replaces them.

use std::fmt::Write;

use meridian::data::day_number;

use crate::slide::{
    Align, Chart, Color, HEAD_HEIGHT, HEIGHT, Item, LEFT, Page, Point, RIGHT, Table, Text, WIDTH,
};

const FONT: &str = "Yu Gothic";
const NS: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" \
xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";
const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const TYPE: &str = "application/vnd.openxmlformats-officedocument";

/// `footer` is at the bottom left of each page, and `warning` beside it.
pub fn write(pages: &[Page], title: &str, footer: &str, warning: &str) -> Vec<u8> {
    let mut files: Vec<(String, Vec<u8>)> = vec![];
    let mut add = |name: &str, body: &str| files.push((name.into(), format!("{XML}{body}").into_bytes()));
    let mut types = String::new();
    let mut slides = vec![("slideMaster", "slideMasters/slideMaster1.xml".to_string())];
    let mut sheets = vec![];
    let mut n_charts = 0;
    for (i, page) in pages.iter().enumerate() {
        let n = i + 1;
        let mut links = vec![("slideLayout", "../slideLayouts/slideLayout1.xml".to_string())];
        if let Some(chart) = &page.chart {
            n_charts += 1;
            links.push(("chart", format!("../charts/chart{n_charts}.xml")));
            let book = format!("embeddings/Microsoft_Excel_Sheet{n_charts}.xlsx");
            add(&format!("ppt/charts/chart{n_charts}.xml"), &chart_xml(chart));
            let to_book = relations(&[("package", format!("../{book}"))]);
            add(&format!("ppt/charts/_rels/chart{n_charts}.xml.rels"), &to_book);
            sheets.push((format!("ppt/{book}"), workbook(chart)));
            types += &part_type(&format!("ppt/charts/chart{n_charts}.xml"), "drawingml.chart");
        }
        add(&format!("ppt/slides/slide{n}.xml"), &slide(page, n, footer, warning));
        add(&format!("ppt/slides/_rels/slide{n}.xml.rels"), &relations(&links));
        types += &part_type(&format!("ppt/slides/slide{n}.xml"), "presentationml.slide");
        slides.push(("slide", format!("slides/slide{n}.xml")));
    }
    slides.push(("theme", "theme/theme1.xml".into()));
    for (part, kind) in [
        ("presentation", "presentationml.presentation.main"),
        ("slideMasters/slideMaster1", "presentationml.slideMaster"),
        ("slideLayouts/slideLayout1", "presentationml.slideLayout"),
        ("theme/theme1", "theme"),
    ] {
        types += &part_type(&format!("ppt/{part}.xml"), kind);
    }
    let ids: String =
        (0..pages.len()).map(|i| format!("<p:sldId id=\"{}\" r:id=\"rId{}\"/>", 256 + i, i + 2)).collect();
    let (w, h) = (emu(WIDTH), emu(HEIGHT));
    add(
        "ppt/presentation.xml",
        &format!(
            "<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/>\
             </p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx=\"{w}\" cy=\"{h}\"/>\
             <p:notesSz cx=\"{h}\" cy=\"{w}\"/></p:presentation>"
        ),
    );
    add("ppt/_rels/presentation.xml.rels", &relations(&slides));
    let to_layout =
        [("slideLayout", "../slideLayouts/slideLayout1.xml".into()), ("theme", "../theme/theme1.xml".into())];
    add("ppt/slideMasters/slideMaster1.xml", &master());
    add("ppt/slideMasters/_rels/slideMaster1.xml.rels", &relations(&to_layout));
    add("ppt/slideLayouts/slideLayout1.xml", &layout());
    let to_master = [("slideMaster", "../slideMasters/slideMaster1.xml".into())];
    add("ppt/slideLayouts/_rels/slideLayout1.xml.rels", &relations(&to_master));
    add("ppt/theme/theme1.xml", &theme());
    add(
        "docProps/core.xml",
        &format!(
            "<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
             xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{}</dc:title></cp:coreProperties>",
            escape(title)
        ),
    );
    add(
        "_rels/.rels",
        &format!(
            "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">\
             <Relationship Id=\"rId1\" Type=\"{REL}/officeDocument\" Target=\"ppt/presentation.xml\"/>\
             <Relationship Id=\"rId2\" Type=\"http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties\" \
             Target=\"docProps/core.xml\"/></Relationships>"
        ),
    );
    types += "<Override PartName=\"/docProps/core.xml\" ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>";
    let types = content_types(&format!(
        "<Default Extension=\"xlsx\" ContentType=\"{TYPE}.spreadsheetml.sheet\"/>{types}"
    ));
    files.insert(0, ("[Content_Types].xml".into(), types));
    files.extend(sheets);
    zip(&files)
}

fn content_types(types: &str) -> Vec<u8> {
    format!(
        "{XML}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>{types}</Types>"
    )
    .into_bytes()
}

fn part_type(part: &str, kind: &str) -> String {
    format!("<Override PartName=\"/{part}\" ContentType=\"{TYPE}.{kind}+xml\"/>")
}

fn relations(targets: &[(&str, String)]) -> String {
    let mut out = String::from(
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">",
    );
    for (i, (kind, target)) in targets.iter().enumerate() {
        let _ = write!(out, "<Relationship Id=\"rId{}\" Type=\"{REL}/{kind}\" Target=\"{target}\"/>", i + 1);
    }
    out + "</Relationships>"
}

/// From pixels.
fn emu(x: f64) -> i64 {
    (x * 9525.0).round() as i64
}

/// From pixels, in hundredths of a point.
fn points(size: f64) -> i64 {
    (size * 75.0).round() as i64
}

fn escape(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '&' => out += "&amp;",
            '<' => out += "&lt;",
            '>' => out += "&gt;",
            '"' => out += "&quot;",
            // Not allowed in XML.
            c if c.is_control() || matches!(c, '\u{fffe}' | '\u{ffff}') => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

/// Those of the theme, in its order after the paper.
const THEME: [(Color, &str, &str); 9] = [
    (Color::Ink, "tx1", "1A1A1A"),
    (Color::Sub, "tx2", "5C5C5C"),
    (Color::Panel, "bg2", "F3F3F3"),
    (Color::Red, "accent1", "C8321E"),
    (Color::Rose, "accent2", "DD7566"),
    (Color::Mid, "accent3", "8F8F8F"),
    (Color::Pale, "accent4", "DCDCDC"),
    (Color::Pink, "accent5", "EFB9B0"),
    (Color::Band, "accent6", "CFCFCF"),
];

fn fill(color: Color, opacity: f64) -> String {
    let alpha =
        if opacity < 1.0 { format!("<a:alpha val=\"{}\"/>", (opacity * 1e5) as i64) } else { String::new() };
    let color = match THEME.iter().find(|c| c.0 == color) {
        Some((_, name, _)) => format!("<a:schemeClr val=\"{name}\">{alpha}</a:schemeClr>"),
        None if color == Color::Face => format!("<a:srgbClr val=\"ECECEC\">{alpha}</a:srgbClr>"),
        None => format!("<a:schemeClr val=\"bg1\">{alpha}</a:schemeClr>"),
    };
    format!("<a:solidFill>{color}</a:solidFill>")
}

fn slide(page: &Page, number: usize, footer: &str, warning: &str) -> String {
    let mut shapes = String::new();
    let mut id = 1;
    let mut next = || {
        id += 1;
        id
    };
    for (i, item) in page.items.iter().enumerate() {
        if let Some(chart) = page.chart.as_ref().filter(|c| c.items.contains(&i)) {
            if i == chart.items.start {
                shapes += &chart_frame(chart, next());
            }
            continue;
        }
        shapes += &match item {
            Item::Text(text) => text_box(text, next()),
            Item::Shape { points, color, opacity } => shape(points, next(), &fill(*color, *opacity), None),
            Item::Line { points, color, width, dashed, arrow } => {
                let dash = if *dashed { "<a:prstDash val=\"dash\"/>" } else { "" };
                let end = if *arrow { "<a:tailEnd type=\"triangle\" w=\"sm\" len=\"sm\"/>" } else { "" };
                let line =
                    format!("<a:ln w=\"{}\">{}{dash}<a:round/>{end}</a:ln>", emu(*width), fill(*color, 1.0));
                shape(points, next(), "<a:noFill/>", Some(&line))
            }
            Item::Table(table) => table_frame(table, next()),
        };
    }
    let small = |x, w, text: &str| crate::slide::text(x, 692.0, w, text).small();
    shapes += &text_box(&small(LEFT, 780.0, footer), next());
    if !warning.is_empty() {
        shapes += &text_box(&small(840.0, 300.0, warning).color(Color::Red).bold(), next());
    }
    shapes += &text_box(&small(RIGHT - 60.0, 60.0, &number.to_string()).right(), next());
    format!("<p:sld {NS}><p:cSld>{}</p:cSld></p:sld>", tree(&shapes))
}

fn tree(shapes: &str) -> String {
    format!(
        "<p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>\
         <p:grpSpPr/>{shapes}</p:spTree>"
    )
}

fn run(text: &str, size: f64, color: Color, bold: bool) -> String {
    format!(
        "<a:r><a:rPr lang=\"ja-JP\" altLang=\"en-US\" sz=\"{}\" b=\"{}\">{}</a:rPr><a:t>{}</a:t></a:r>",
        points(size),
        u8::from(bold),
        fill(color, 1.0),
        escape(text)
    )
}

fn alignment(align: Align) -> &'static str {
    match align {
        Align::Left => "l",
        Align::Center => "ctr",
        Align::Right => "r",
    }
}

fn text_box(t: &Text, id: usize) -> String {
    let height = t.size * t.line_height * crate::slide::lines(&t.text, t.size, t.w) as f64;
    let (kind, place, shape) = if t.title {
        ("<p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr>", "<p:nvPr><p:ph type=\"title\"/></p:nvPr>", "")
    } else {
        (
            "<p:cNvSpPr txBox=\"1\"/>",
            "<p:nvPr/>",
            "<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom><a:noFill/>",
        )
    };
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"{} {id}\"/>{kind}{place}</p:nvSpPr><p:spPr>{}{shape}</p:spPr>\
         <p:txBody><a:bodyPr wrap=\"square\" lIns=\"0\" tIns=\"0\" rIns=\"0\" bIns=\"0\" anchor=\"t\"/><a:lstStyle/>\
         <a:p><a:pPr algn=\"{}\"><a:lnSpc><a:spcPts val=\"{}\"/></a:lnSpc></a:pPr>{}</a:p></p:txBody></p:sp>",
        if t.title { "タイトル" } else { "文字" },
        frame("a", [t.x, t.y, t.w, height]),
        alignment(t.align),
        points(t.size * t.line_height),
        run(&t.text, t.size, t.color, t.bold)
    )
}

fn frame(ns: &str, [x, y, w, h]: [f64; 4]) -> String {
    format!(
        "<{ns}:xfrm><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></{ns}:xfrm>",
        emu(x),
        emu(y),
        emu(w),
        emu(h)
    )
}

/// A closed shape, or an open one if there is a line.
fn shape(path: &[Point], id: usize, fill: &str, line: Option<&str>) -> String {
    let least = |of: fn(&Point) -> f64| path.iter().map(of).fold(f64::INFINITY, f64::min);
    let most = |of: fn(&Point) -> f64| path.iter().map(of).fold(f64::NEG_INFINITY, f64::max);
    let (x, y) = (least(|p| p.0), least(|p| p.1));
    let (w, h) = (most(|p| p.0) - x, most(|p| p.1) - y);
    let is_rect = line.is_none()
        && matches!(path, [a, b, c, d] if a.1 == b.1 && b.0 == c.0 && c.1 == d.1 && d.0 == a.0);
    let geometry = if is_rect {
        "<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>".to_string()
    } else {
        let mut steps = String::new();
        for (i, p) in path.iter().enumerate() {
            let to = if i == 0 { "moveTo" } else { "lnTo" };
            let _ = write!(steps, "<a:{to}><a:pt x=\"{}\" y=\"{}\"/></a:{to}>", emu(p.0 - x), emu(p.1 - y));
        }
        let (closed, filled) = if line.is_none() { ("<a:close/>", "") } else { ("", " fill=\"none\"") };
        format!(
            "<a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/><a:rect l=\"0\" t=\"0\" r=\"r\" b=\"b\"/>\
             <a:pathLst><a:path w=\"{}\" h=\"{}\"{filled}>{steps}{closed}</a:path></a:pathLst></a:custGeom>",
            emu(w),
            emu(h)
        )
    };
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"図形 {id}\"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr>\
         <p:spPr>{}{geometry}{fill}{}</p:spPr></p:sp>",
        frame("a", [x, y, w, h]),
        line.unwrap_or("<a:ln><a:noFill/></a:ln>")
    )
}

fn table_frame(t: &Table, id: usize) -> String {
    let grid: String = t.widths.iter().map(|w| format!("<a:gridCol w=\"{}\"/>", emu(*w))).collect();
    let n = t.rows.len();
    let mut rows = String::new();
    for (i, row) in std::iter::once(&t.head).chain(&t.rows).enumerate() {
        let height = if i == 0 { HEAD_HEIGHT } else { t.row_height };
        let _ = write!(rows, "<a:tr h=\"{}\">", emu(height));
        // Under the names, above a total and at the end.
        let strong = i == 0 || i == n || (t.foot && i == n - 1);
        let below = fill(if strong { Color::Ink } else { Color::Pale }, 1.0);
        for (j, cell) in row.iter().enumerate() {
            let (size, color) = match i {
                0 => (13.0, Color::Sub),
                i if i <= t.n_red => (t.size, Color::Red),
                _ => (t.size, Color::Ink),
            };
            let none = |side| format!("<a:ln{side} w=\"0\"><a:noFill/></a:ln{side}>");
            let _ = write!(
                rows,
                "<a:tc><a:txBody><a:bodyPr/><a:lstStyle/><a:p><a:pPr algn=\"{}\"/>{}</a:p></a:txBody>\
                 <a:tcPr marL=\"0\" marR=\"{}\" marT=\"0\" marB=\"0\" anchor=\"ctr\">{}{}{}\
                 <a:lnB w=\"9525\">{below}</a:lnB><a:noFill/></a:tcPr></a:tc>",
                alignment(if t.right[j] { Align::Right } else { Align::Left }),
                run(cell, size, color, i > 0 && (j == 0 || (t.foot && i == n))),
                emu(if j + 1 == row.len() { 0.0 } else { 14.0 }),
                none("L"),
                none("R"),
                none("T"),
            );
        }
        rows += "</a:tr>";
    }
    let height = HEAD_HEIGHT + t.row_height * n as f64;
    format!(
        "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"{id}\" name=\"表 {id}\"/><p:cNvGraphicFramePr>\
         <a:graphicFrameLocks noGrp=\"1\"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr>{}<a:graphic>\
         <a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"><a:tbl><a:tblPr/>\
         <a:tblGrid>{grid}</a:tblGrid>{rows}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>",
        frame("p", [t.x, t.y, t.widths.iter().sum(), height])
    )
}

fn chart_frame(chart: &Chart, id: usize) -> String {
    format!(
        "<p:graphicFrame><p:nvGraphicFramePr><p:cNvPr id=\"{id}\" name=\"{}\"/><p:cNvGraphicFramePr/><p:nvPr/>\
         </p:nvGraphicFramePr>{}<a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/chart\">\
         <c:chart xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" r:id=\"rId2\"/></a:graphicData>\
         </a:graphic></p:graphicFrame>",
        escape(&chart.name),
        frame("p", chart.place)
    )
}

/// As in a sheet, where 2021-01-25 is 44221.
fn sheet_day(date: &str) -> i64 {
    day_number(date).unwrap_or_default() - 693_594
}

fn chart_xml(chart: &Chart) -> String {
    let n = chart.dates.len();
    let values = |of: &mut dyn Iterator<Item = String>| -> String {
        of.enumerate().map(|(i, v)| format!("<c:pt idx=\"{i}\"><c:v>{v}</c:v></c:pt>")).collect()
    };
    let days = values(&mut chart.dates.iter().map(|d| sheet_day(d).to_string()));
    let mut series = String::new();
    for (i, (name, color, width, y)) in chart.series.iter().enumerate() {
        let column = char::from(b'B' + i as u8);
        let _ = write!(
            series,
            "<c:ser><c:idx val=\"{i}\"/><c:order val=\"{i}\"/><c:tx><c:strRef><c:f>Sheet1!${column}$1</c:f><c:strCache>\
             <c:ptCount val=\"1\"/><c:pt idx=\"0\"><c:v>{}</c:v></c:pt></c:strCache></c:strRef></c:tx>\
             <c:spPr><a:ln w=\"{}\" cap=\"rnd\">{}<a:round/></a:ln></c:spPr><c:marker><c:symbol val=\"none\"/></c:marker>\
             <c:cat><c:numRef><c:f>Sheet1!$A$2:$A${last}</c:f><c:numCache><c:formatCode>yyyy\\-mm\\-dd</c:formatCode>\
             <c:ptCount val=\"{n}\"/>{days}</c:numCache></c:numRef></c:cat>\
             <c:val><c:numRef><c:f>Sheet1!${column}$2:${column}${last}</c:f><c:numCache><c:formatCode>#,##0</c:formatCode>\
             <c:ptCount val=\"{n}\"/>{}</c:numCache></c:numRef></c:val><c:smooth val=\"0\"/></c:ser>",
            escape(name),
            emu(*width),
            fill(*color, 1.0),
            values(&mut y.iter().map(f64::to_string)),
            last = n + 1,
        );
    }
    let span = sheet_day(&chart.dates[n - 1]) - sheet_day(&chart.dates[0]);
    let (format, unit, step) = match span {
        900.. => ("yyyy&quot;年&quot;", "years", 1),
        250.. => ("yyyy/m", "months", 3),
        _ => ("yyyy/m", "months", 1),
    };
    let text = format!(
        "<c:txPr><a:bodyPr/><a:lstStyle/><a:p><a:pPr><a:defRPr sz=\"1000\">{}</a:defRPr></a:pPr>\
         <a:endParaRPr lang=\"ja-JP\"/></a:p></c:txPr>",
        fill(Color::Sub, 1.0)
    );
    let axis = |color| format!("<c:spPr><a:ln w=\"9525\">{}</a:ln></c:spPr>", fill(color, 1.0));
    format!(
        "<c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" \
         xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"{REL}\"><c:date1904 val=\"0\"/>\
         <c:roundedCorners val=\"0\"/><c:chart><c:autoTitleDeleted val=\"1\"/><c:plotArea><c:layout/><c:lineChart>\
         <c:grouping val=\"standard\"/><c:varyColors val=\"0\"/>{series}<c:marker val=\"1\"/><c:axId val=\"1\"/><c:axId val=\"2\"/>\
         </c:lineChart><c:dateAx><c:axId val=\"1\"/><c:scaling><c:orientation val=\"minMax\"/></c:scaling>\
         <c:delete val=\"0\"/><c:axPos val=\"b\"/><c:numFmt formatCode=\"{format}\" sourceLinked=\"0\"/>\
         <c:majorTickMark val=\"out\"/><c:minorTickMark val=\"none\"/><c:tickLblPos val=\"low\"/>{}<c:crossAx val=\"2\"/>\
         <c:crosses val=\"autoZero\"/><c:auto val=\"1\"/><c:lblOffset val=\"100\"/><c:baseTimeUnit val=\"days\"/>\
         <c:majorUnit val=\"{step}\"/><c:majorTimeUnit val=\"{unit}\"/></c:dateAx><c:valAx><c:axId val=\"2\"/><c:scaling>\
         <c:orientation val=\"minMax\"/><c:max val=\"{}\"/><c:min val=\"0\"/></c:scaling><c:delete val=\"0\"/><c:axPos val=\"l\"/>\
         <c:majorGridlines>{}</c:majorGridlines><c:numFmt formatCode=\"#,##0\" sourceLinked=\"0\"/><c:majorTickMark val=\"none\"/>\
         <c:minorTickMark val=\"none\"/><c:tickLblPos val=\"nextTo\"/><c:spPr><a:ln><a:noFill/></a:ln></c:spPr>\
         <c:crossAx val=\"1\"/><c:crosses val=\"autoZero\"/><c:crossBetween val=\"midCat\"/><c:majorUnit val=\"{}\"/></c:valAx>\
         </c:plotArea><c:plotVisOnly val=\"1\"/><c:dispBlanksAs val=\"gap\"/></c:chart>{text}\
         <c:externalData r:id=\"rId1\"><c:autoUpdate val=\"0\"/></c:externalData></c:chartSpace>",
        axis(Color::Ink),
        chart.max,
        axis(Color::Pale),
        chart.step,
    )
}

/// The numbers of a chart, which PowerPoint opens for "edit data".
fn workbook(chart: &Chart) -> Vec<u8> {
    let main = "xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"";
    let name = |t: &str| format!("<c t=\"inlineStr\"><is><t>{}</t></is></c>", escape(t));
    let names: String = chart.series.iter().map(|s| name(&s.0)).collect();
    let mut rows = format!("<row>{}{names}</row>", name("日付"));
    for (i, date) in chart.dates.iter().enumerate() {
        let values: String = chart.series.iter().map(|s| format!("<c><v>{}</v></c>", s.3[i])).collect();
        let _ = write!(rows, "<row><c s=\"1\"><v>{}</v></c>{values}</row>", sheet_day(date));
    }
    let types = [("workbook", "sheet.main"), ("worksheets/sheet1", "worksheet"), ("styles", "styles")];
    let types: String =
        types.iter().map(|(p, k)| part_type(&format!("xl/{p}.xml"), &format!("spreadsheetml.{k}"))).collect();
    let file = |name: &str, body: String| (name.to_string(), format!("{XML}{body}").into_bytes());
    zip(&[
        ("[Content_Types].xml".into(), content_types(&types)),
        file("_rels/.rels", relations(&[("officeDocument", "xl/workbook.xml".into())])),
        file(
            "xl/workbook.xml",
            format!(
                "<workbook {main} xmlns:r=\"{REL}\"><sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>"
            ),
        ),
        file(
            "xl/_rels/workbook.xml.rels",
            relations(&[("worksheet", "worksheets/sheet1.xml".into()), ("styles", "styles.xml".into())]),
        ),
        file(
            "xl/styles.xml",
            format!(
                "<styleSheet {main}><fonts count=\"1\"><font><sz val=\"11\"/><name val=\"{FONT}\"/></font></fonts>\
                 <fills count=\"2\"><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill></fills>\
                 <borders count=\"1\"><border/></borders><cellStyleXfs count=\"1\"><xf/></cellStyleXfs>\
                 <cellXfs count=\"2\"><xf xfId=\"0\"/><xf numFmtId=\"14\" xfId=\"0\" applyNumberFormat=\"1\"/></cellXfs></styleSheet>"
            ),
        ),
        file(
            "xl/worksheets/sheet1.xml",
            format!(
                "<worksheet {main}><cols><col min=\"1\" max=\"3\" width=\"14\" customWidth=\"1\"/></cols><sheetData>{rows}</sheetData></worksheet>"
            ),
        ),
    ])
}

fn title_place() -> String {
    format!(
        "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"タイトル\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr>\
         <p:ph type=\"title\"/></p:nvPr></p:nvSpPr><p:spPr>{}<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></p:spPr>\
         <p:txBody><a:bodyPr lIns=\"0\" tIns=\"0\" rIns=\"0\" bIns=\"0\"/><a:lstStyle/><a:p><a:r><a:rPr lang=\"ja-JP\"/>\
         <a:t>タイトル</a:t></a:r></a:p></p:txBody></p:sp>",
        frame("a", [LEFT, 34.0, RIGHT - LEFT, 38.0])
    )
}

fn master() -> String {
    let style = |name: &str, size| {
        format!(
            "<p:{name}><a:lvl1pPr algn=\"l\"><a:buNone/><a:defRPr sz=\"{size}\">{}<a:latin typeface=\"+mn-lt\"/>\
             <a:ea typeface=\"+mn-ea\"/></a:defRPr></a:lvl1pPr></p:{name}>",
            fill(Color::Ink, 1.0)
        )
    };
    format!(
        "<p:sldMaster {NS}><p:cSld><p:bg><p:bgPr>{}<a:effectLst/></p:bgPr></p:bg>{}</p:cSld>\
         <p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" \
         accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/>\
         <p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"rId1\"/></p:sldLayoutIdLst>\
         <p:txStyles>{}{}{}</p:txStyles></p:sldMaster>",
        fill(Color::Paper, 1.0),
        tree(&title_place()),
        style("titleStyle", 2100),
        style("bodyStyle", 1200),
        style("otherStyle", 1200)
    )
}

fn layout() -> String {
    format!(
        "<p:sldLayout {NS} type=\"titleOnly\"><p:cSld name=\"タイトルのみ\">{}</p:cSld></p:sldLayout>",
        tree(&title_place())
    )
}

fn theme() -> String {
    let rgb = |name: &str, hex: &str| format!("<a:{name}><a:srgbClr val=\"{hex}\"/></a:{name}>");
    let mut colors = String::new();
    for (name, of) in [("dk1", "tx1"), ("lt1", ""), ("dk2", "tx2"), ("lt2", "bg2")] {
        colors += &rgb(name, THEME.iter().find(|c| c.1 == of).map_or("FFFFFF", |c| c.2));
    }
    THEME.iter().filter(|c| c.1.starts_with("accent")).for_each(|c| colors += &rgb(c.1, c.2));
    colors += &(rgb("hlink", "1A1A1A") + &rgb("folHlink", "5C5C5C"));
    let font = format!("<a:latin typeface=\"{FONT}\"/><a:ea typeface=\"{FONT}\"/><a:cs typeface=\"\"/>");
    let same = "<a:solidFill><a:schemeClr val=\"phClr\"/></a:solidFill>";
    format!(
        "<a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" name=\"レポート\"><a:themeElements>\
         <a:clrScheme name=\"レポート\">{colors}</a:clrScheme><a:fontScheme name=\"レポート\"><a:majorFont>{font}</a:majorFont>\
         <a:minorFont>{font}</a:minorFont></a:fontScheme><a:fmtScheme name=\"レポート\"><a:fillStyleLst>{fills}</a:fillStyleLst>\
         <a:lnStyleLst>{lines}</a:lnStyleLst><a:effectStyleLst>{effects}</a:effectStyleLst><a:bgFillStyleLst>{fills}</a:bgFillStyleLst>\
         </a:fmtScheme></a:themeElements></a:theme>",
        fills = same.repeat(3),
        lines = format!("<a:ln w=\"9525\">{same}</a:ln>").repeat(3),
        effects = "<a:effectStyle><a:effectLst/></a:effectStyle>".repeat(3),
    )
}

/// An archive without compression, which is all that an Office file needs.
fn zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let (mut out, mut list) = (vec![], vec![]);
    for (name, body) in files {
        let offset = out.len() as u32;
        let size = body.len() as u32;
        // Version 2.0, names in UTF-8, stored, 1980-01-01 0:00.
        let mut head = vec![];
        [20u16, 0x800, 0, 0, 0x21].iter().for_each(|v| head.extend(v.to_le_bytes()));
        [crc32(body), size, size].iter().for_each(|v| head.extend(v.to_le_bytes()));
        [name.len() as u16, 0].iter().for_each(|v| head.extend(v.to_le_bytes()));
        out.extend(b"PK\x03\x04");
        out.extend(&head);
        out.extend(name.as_bytes());
        out.extend(body);
        list.extend(b"PK\x01\x02\x14\x00");
        list.extend(&head);
        // No comment, first disk, no attributes.
        list.extend([0; 10]);
        list.extend(offset.to_le_bytes());
        list.extend(name.as_bytes());
    }
    let (n, start, size) = (files.len() as u16, out.len() as u32, list.len() as u32);
    out.extend(list);
    out.extend(b"PK\x05\x06\0\0\0\0");
    [n, n].iter().for_each(|v| out.extend(v.to_le_bytes()));
    [size, start].iter().for_each(|v| out.extend(v.to_le_bytes()));
    out.extend([0, 0]);
    out
}

fn crc32(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(!0u32, |crc, b| {
        (0..8).fold(crc ^ u32::from(*b), |c, _| if c & 1 == 1 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_values() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(sheet_day("2021-01-25"), 44221);
        assert_eq!(escape("a<b>&\"\u{1}"), "a&lt;b&gt;&amp;&quot; ");
    }
}
