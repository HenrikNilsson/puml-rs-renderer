//! Sequence diagram parser and resvg-safe SVG renderer.

use std::fmt::Write as _;

use crate::svg::{escape_xml, estimate_width};
use crate::{DiagramTheme, MeasureWidthFn, RenderError, TextStyle};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Participant {
    id: String,
    label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SequenceItem {
    Message {
        from: usize,
        to: usize,
        label: String,
        dashed: bool,
    },
    Note {
        placement: NotePlacement,
        target: usize,
        target_end: Option<usize>,
        text: String,
    },
    FrameStart {
        kind: String,
        label: String,
    },
    FrameElse {
        label: String,
    },
    FrameEnd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotePlacement {
    LeftOf,
    RightOf,
    Over,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SequenceDiagram {
    title: Option<String>,
    participants: Vec<Participant>,
    items: Vec<SequenceItem>,
}

const PARTICIPANT_KEYWORDS: &[&str] = &[
    "participant ",
    "actor ",
    "boundary ",
    "control ",
    "entity ",
    "database ",
    "collections ",
];

const FRAME_KEYWORDS: &[&str] = &["alt", "opt", "loop", "par", "break", "critical", "group"];

pub(crate) fn render(
    source: &str,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn>,
) -> Result<String, RenderError> {
    let diagram = parse_sequence(source)?;
    Ok(render_sequence_svg(&diagram, theme, measure_width))
}

fn parse_participant_decl(rest: &str) -> (String, String) {
    let trimmed = rest.trim();
    if let Some((label, id)) = trimmed.split_once(" as ") {
        (
            id.trim().trim_matches('"').to_string(),
            label.trim().trim_matches('"').to_string(),
        )
    } else {
        let name = trimmed.trim_matches('"').to_string();
        (name.clone(), name)
    }
}

fn parse_sequence(source: &str) -> Result<SequenceDiagram, RenderError> {
    let mut title: Option<String> = None;
    let mut participants: Vec<Participant> = Vec::new();
    let mut items: Vec<SequenceItem> = Vec::new();

    let mut get_or_add = |id: &str, label: Option<&str>| -> usize {
        let id = id.trim().trim_matches('"');
        if let Some(idx) = participants.iter().position(|p| p.id == id) {
            idx
        } else {
            let idx = participants.len();
            participants.push(Participant {
                id: id.to_string(),
                label: label.unwrap_or(id).to_string(),
            });
            idx
        }
    };

    for raw_line in source.lines() {
        let line = raw_line.trim();
        if line.is_empty()
            || line.starts_with('\'')
            || line.starts_with("@startuml")
            || line.starts_with("@enduml")
            || line.starts_with("activate ")
            || line.starts_with("deactivate ")
            || line == "autonumber"
            || line.starts_with("skinparam ")
        {
            continue;
        }

        if let Some(rest) = line.strip_prefix("title ") {
            title = Some(rest.trim().to_string());
            continue;
        }

        if let Some(rest) = PARTICIPANT_KEYWORDS
            .iter()
            .find_map(|kw| line.strip_prefix(kw))
        {
            let (id, label) = parse_participant_decl(rest);
            get_or_add(&id, Some(&label));
            continue;
        }

        if let Some(note) = parse_note(line, &mut get_or_add) {
            items.push(note);
            continue;
        }

        if line == "end" {
            items.push(SequenceItem::FrameEnd);
            continue;
        }

        if let Some(rest) = line.strip_prefix("else") {
            items.push(SequenceItem::FrameElse {
                label: rest.trim().to_string(),
            });
            continue;
        }

        if let Some((kind, label)) = parse_frame_start(line) {
            items.push(SequenceItem::FrameStart { kind, label });
            continue;
        }

        if let Some((lhs, rhs_label, dashed, reverse)) = split_arrow(line) {
            let (rhs, label) = match rhs_label.split_once(':') {
                Some((r, l)) => (r.trim(), l.trim().to_string()),
                None => (rhs_label.trim(), String::new()),
            };
            let a = get_or_add(lhs, None);
            let b = get_or_add(rhs, None);
            let (from, to) = if reverse { (b, a) } else { (a, b) };
            items.push(SequenceItem::Message {
                from,
                to,
                label,
                dashed,
            });
        } else {
            return Err(RenderError::Unsupported(line.to_string()));
        }
    }

    if participants.is_empty() && items.is_empty() {
        return Err(RenderError::Empty);
    }

    Ok(SequenceDiagram {
        title,
        participants,
        items,
    })
}

fn parse_frame_start(line: &str) -> Option<(String, String)> {
    for &kw in FRAME_KEYWORDS {
        if line == kw {
            return Some((kw.to_string(), String::new()));
        }
        if let Some(rest) = line.strip_prefix(kw)
            && rest.starts_with(char::is_whitespace)
        {
            return Some((kw.to_string(), rest.trim().to_string()));
        }
    }
    None
}

fn parse_note(
    line: &str,
    get_or_add: &mut impl FnMut(&str, Option<&str>) -> usize,
) -> Option<SequenceItem> {
    let lower = line.to_ascii_lowercase();
    let (placement, rest_start) = if lower.starts_with("note left of ") {
        (NotePlacement::LeftOf, "note left of ".len())
    } else if lower.starts_with("note right of ") {
        (NotePlacement::RightOf, "note right of ".len())
    } else if lower.starts_with("note over ") {
        (NotePlacement::Over, "note over ".len())
    } else {
        return None;
    };

    let rest = &line[rest_start..];
    let (targets_str, text) = rest.split_once(':')?;
    let mut parts = targets_str
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let first = parts.next()?;
    let target = get_or_add(first, None);
    let target_end = parts.next().map(|second| get_or_add(second, None));

    Some(SequenceItem::Note {
        placement,
        target,
        target_end,
        text: text.trim().to_string(),
    })
}

fn split_arrow(line: &str) -> Option<(&str, &str, bool, bool)> {
    for (arrow, dashed, reverse) in [
        ("-->", true, false),
        ("->", false, false),
        ("<--", true, true),
        ("<-", false, true),
    ] {
        if let Some((lhs, rhs)) = line.split_once(arrow) {
            return Some((lhs.trim(), rhs.trim(), dashed, reverse));
        }
    }
    None
}

fn render_sequence_svg(
    diagram: &SequenceDiagram,
    theme: &DiagramTheme,
    measure_width: Option<&MeasureWidthFn>,
) -> String {
    let padding = 24.0;
    let box_pad_x = 18.0;
    let box_height = 36.0;
    let col_gap = 64.0;
    let msg_gap = 46.0;
    let note_gap = 38.0;
    let frame_step = 26.0;
    let header_gap = 28.0;

    let bold_style = TextStyle {
        font_family: &theme.font_family,
        font_size: theme.font_size,
        font_weight: "600",
    };
    let normal_style = TextStyle {
        font_family: &theme.font_family,
        font_size: theme.font_size,
        font_weight: "normal",
    };

    let title_height = if diagram.title.is_some() { 32.0 } else { 0.0 };

    let mut box_widths = Vec::with_capacity(diagram.participants.len());
    for participant in &diagram.participants {
        let w = estimate_width(&participant.label, &bold_style, measure_width).max(48.0)
            + box_pad_x * 2.0;
        box_widths.push(w);
    }

    let mut centers = Vec::with_capacity(diagram.participants.len());
    let mut cursor_x = padding;
    for w in &box_widths {
        centers.push(cursor_x + w / 2.0);
        cursor_x += w + col_gap;
    }

    let content_width = (cursor_x - col_gap + padding).max(220.0);
    let top_y = padding + title_height;
    let lifeline_start = top_y + box_height;

    let total_rows_height: f64 = diagram
        .items
        .iter()
        .map(|item| match item {
            SequenceItem::Message { .. } => msg_gap,
            SequenceItem::Note { .. } => note_gap,
            SequenceItem::FrameStart { .. } | SequenceItem::FrameElse { .. } => frame_step,
            SequenceItem::FrameEnd => 18.0,
        })
        .sum();

    let lifeline_end = lifeline_start + header_gap + total_rows_height + 16.0;
    let bottom_box_y = lifeline_end;
    let height = bottom_box_y + box_height + padding;

    let mut svg = String::new();
    let _ = writeln!(
        svg,
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{content_width:.1}" height="{height:.1}" viewBox="0 0 {content_width:.1} {height:.1}" font-family="{font}">"#,
        font = escape_xml(&theme.font_family),
    );
    let _ = writeln!(
        svg,
        r#"  <rect width="{content_width:.1}" height="{height:.1}" fill="{bg}" rx="6"/>"#,
        bg = escape_xml(&theme.background),
    );
    let _ = writeln!(
        svg,
        r#"  <defs><marker id="puml-arrow" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" markerHeight="7" orient="auto-start-reverse"><path d="M 0 0 L 10 5 L 0 10 z" fill="{accent}"/></marker></defs>"#,
        accent = escape_xml(&theme.accent),
    );

    if let Some(title) = &diagram.title {
        let title_x = content_width / 2.0;
        let title_y = padding + theme.font_size as f64 * 0.8;
        let _ = writeln!(
            svg,
            r#"  <text x="{title_x:.1}" y="{title_y:.1}" text-anchor="middle" font-size="{fs:.1}" font-weight="700" fill="{text}">{label}</text>"#,
            fs = theme.font_size + 2.0,
            text = escape_xml(&theme.text),
            label = escape_xml(title),
        );
    }

    // Lifelines
    for &cx in &centers {
        let _ = writeln!(
            svg,
            r#"  <line x1="{cx:.1}" y1="{lifeline_start:.1}" x2="{cx:.1}" y2="{lifeline_end:.1}" stroke="{border}" stroke-dasharray="4 4" stroke-width="1.2"/>"#,
            border = escape_xml(&theme.border),
        );
    }

    // Top & bottom participant boxes
    for box_y in [top_y, bottom_box_y] {
        for ((participant, &w), &cx) in diagram
            .participants
            .iter()
            .zip(box_widths.iter())
            .zip(centers.iter())
        {
            let x = cx - w / 2.0;
            let ty = box_y + box_height / 2.0 + theme.font_size as f64 * 0.35;
            let _ = writeln!(
                svg,
                r#"  <rect x="{x:.1}" y="{box_y:.1}" width="{w:.1}" height="{box_height:.1}" rx="4" fill="{surface}" stroke="{border}" stroke-width="1.5"/>"#,
                surface = escape_xml(&theme.surface),
                border = escape_xml(&theme.border),
            );
            let _ = writeln!(
                svg,
                r#"  <text x="{cx:.1}" y="{ty:.1}" text-anchor="middle" font-size="{fs:.1}" font-weight="600" fill="{text}">{label}</text>"#,
                fs = theme.font_size,
                text = escape_xml(&theme.text),
                label = escape_xml(&participant.label),
            );
        }
    }

    // Render items & track frame stack
    let mut y = lifeline_start + header_gap;
    let mut frames: Vec<(f64, String, String)> = Vec::new();
    let frame_left = padding * 0.6;
    let frame_right = content_width - padding * 0.6;

    for item in &diagram.items {
        match item {
            SequenceItem::FrameStart { kind, label } => {
                frames.push((y, kind.clone(), label.clone()));
                y += frame_step;
            }
            SequenceItem::FrameElse { label } => {
                let mid_y = y + frame_step * 0.35;
                let _ = writeln!(
                    svg,
                    r#"  <line x1="{frame_left:.1}" y1="{mid_y:.1}" x2="{frame_right:.1}" y2="{mid_y:.1}" stroke="{border}" stroke-dasharray="4 3" stroke-width="1.1"/>"#,
                    border = escape_xml(&theme.border),
                );
                if !label.is_empty() {
                    let _ = writeln!(
                        svg,
                        r#"  <text x="{:.1}" y="{:.1}" font-size="{fs:.1}" font-style="italic" fill="{text}">[{label}]</text>"#,
                        frame_left + 8.0,
                        mid_y + theme.font_size as f64 + 1.0,
                        fs = theme.font_size - 1.5,
                        text = escape_xml(&theme.text),
                        label = escape_xml(label),
                    );
                }
                y += frame_step;
            }
            SequenceItem::FrameEnd => {
                let bottom_y = y + 6.0;
                if let Some((start_y, kind, label)) = frames.pop() {
                    let frame_h = (bottom_y - start_y).max(frame_step);
                    let frame_w = frame_right - frame_left;
                    let _ = writeln!(
                        svg,
                        r#"  <rect x="{frame_left:.1}" y="{start_y:.1}" width="{frame_w:.1}" height="{frame_h:.1}" fill="none" stroke="{border}" stroke-width="1.2" rx="3"/>"#,
                        border = escape_xml(&theme.border),
                    );
                    let kw_w = estimate_width(&kind, &bold_style, measure_width) + 14.0;
                    let _ = writeln!(
                        svg,
                        r#"  <rect x="{frame_left:.1}" y="{start_y:.1}" width="{kw_w:.1}" height="18" fill="{container}" stroke="{border}" stroke-width="1.0" rx="2"/>"#,
                        container = escape_xml(&theme.container),
                        border = escape_xml(&theme.border),
                    );
                    let _ = writeln!(
                        svg,
                        r#"  <text x="{:.1}" y="{:.1}" font-size="{fs:.1}" font-weight="600" fill="{text}">{kind}</text>"#,
                        frame_left + 6.0,
                        start_y + 13.0,
                        fs = theme.font_size - 2.0,
                        text = escape_xml(&theme.text),
                        kind = escape_xml(&kind),
                    );
                    if !label.is_empty() {
                        let _ = writeln!(
                            svg,
                            r#"  <text x="{:.1}" y="{:.1}" font-size="{fs:.1}" fill="{text}">[{label}]</text>"#,
                            frame_left + kw_w + 8.0,
                            start_y + 13.0,
                            fs = theme.font_size - 2.0,
                            text = escape_xml(&theme.text),
                            label = escape_xml(&label),
                        );
                    }
                }
                y += 18.0;
            }
            SequenceItem::Note {
                placement,
                target,
                target_end,
                text,
            } => {
                let tw = estimate_width(text, &normal_style, measure_width).max(52.0);
                let nw = tw + 16.0;
                let nh = 26.0;
                let ny = y + (note_gap - nh) / 2.0;
                let nx = match placement {
                    NotePlacement::LeftOf => centers[*target] - nw - 10.0,
                    NotePlacement::RightOf => centers[*target] + 10.0,
                    NotePlacement::Over => {
                        let c1 = centers[*target];
                        let c2 = target_end.map_or(c1, |idx| centers[idx]);
                        (c1 + c2) / 2.0 - nw / 2.0
                    }
                };
                let _ = writeln!(
                    svg,
                    r#"  <rect x="{nx:.1}" y="{ny:.1}" width="{nw:.1}" height="{nh:.1}" rx="3" fill="{container}" stroke="{border}" stroke-width="1.1"/>"#,
                    container = escape_xml(&theme.container),
                    border = escape_xml(&theme.border),
                );
                let _ = writeln!(
                    svg,
                    r#"  <text x="{:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" fill="{text_color}">{label}</text>"#,
                    nx + nw / 2.0,
                    ny + nh / 2.0 + 4.0,
                    fs = theme.font_size - 1.5,
                    text_color = escape_xml(&theme.text),
                    label = escape_xml(text),
                );
                y += note_gap;
            }
            SequenceItem::Message {
                from,
                to,
                label,
                dashed,
            } => {
                let line_y = y + msg_gap * 0.5;
                let x1 = centers[*from];
                let x2 = centers[*to];
                let dash = if *dashed {
                    r#" stroke-dasharray="6 4""#
                } else {
                    ""
                };
                if from == to {
                    let loop_w = 34.0;
                    let loop_h = 20.0;
                    let _ = writeln!(
                        svg,
                        r#"  <path d="M {x1:.1} {line_y:.1} H {:.1} V {:.1} H {x1:.1}" fill="none" stroke="{accent}" stroke-width="1.5"{dash} marker-end="url(#puml-arrow)"/>"#,
                        x1 + loop_w,
                        line_y + loop_h,
                        accent = escape_xml(&theme.accent),
                    );
                    if !label.is_empty() {
                        let _ = writeln!(
                            svg,
                            r#"  <text x="{:.1}" y="{:.1}" text-anchor="start" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
                            x1 + loop_w + 6.0,
                            line_y + loop_h / 2.0 + 4.0,
                            fs = theme.font_size,
                            text = escape_xml(&theme.text),
                            label = escape_xml(label),
                        );
                    }
                } else {
                    let _ = writeln!(
                        svg,
                        r#"  <line x1="{x1:.1}" y1="{line_y:.1}" x2="{x2:.1}" y2="{line_y:.1}" stroke="{accent}" stroke-width="1.5"{dash} marker-end="url(#puml-arrow)"/>"#,
                        accent = escape_xml(&theme.accent),
                    );
                    if !label.is_empty() {
                        let mid = (x1 + x2) / 2.0;
                        let lw = estimate_width(label, &normal_style, measure_width);
                        let lx = mid - lw / 2.0 - 4.0;
                        let ly = line_y - theme.font_size as f64 - 4.0;
                        let _ = writeln!(
                            svg,
                            r#"  <rect x="{lx:.1}" y="{ly:.1}" width="{:.1}" height="{:.1}" fill="{bg}" rx="2"/>"#,
                            lw + 8.0,
                            theme.font_size as f64 + 4.0,
                            bg = escape_xml(&theme.background),
                        );
                        let _ = writeln!(
                            svg,
                            r#"  <text x="{mid:.1}" y="{:.1}" text-anchor="middle" font-size="{fs:.1}" fill="{text}">{label}</text>"#,
                            line_y - 6.0,
                            fs = theme.font_size,
                            text = escape_xml(&theme.text),
                            label = escape_xml(label),
                        );
                    }
                }
                y += msg_gap;
            }
        }
    }

    svg.push_str("</svg>\n");
    svg
}
