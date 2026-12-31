//! Rendering. Uses the terminal's own colours so it works on light and dark themes.

use ratatui::{
    prelude::*,
    widgets::{Block, BorderType, Cell, Clear, Paragraph, Row, Table, Wrap},
};

use crate::app::App;
use crate::process::{Port, Sort, View};

const ACCENT: Color = Color::Cyan;

fn dim() -> Style {
    Style::new().add_modifier(Modifier::DIM)
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let detail_height = if frame.area().height >= 18 { 6 } else { 0 };
    let [header, body, detail, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(detail_height),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    draw_header(frame, app, header);
    draw_table(frame, app, body);
    draw_detail(frame, app, detail);
    draw_footer(frame, app, footer);
    draw_confirm(frame, app);
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect) {
    let mut spans = vec![Span::styled(" rip ", Style::new().fg(Color::Red).bold()), Span::raw(" ")];
    for (index, view) in View::ALL.into_iter().enumerate() {
        let style = if view == app.view {
            Style::new().fg(Color::Black).bg(ACCENT).bold()
        } else {
            dim()
        };
        spans.push(Span::styled(format!(" {} {} ", index + 1, view.title()), style));
        spans.push(Span::raw(" "));
    }
    frame.render_widget(Line::from(spans), area);

    let memory: u64 = app.rows.iter().map(|r| r.rss_kb).sum();
    let summary = format!(
        "{} shown · {} · by {} ",
        app.rows.len(),
        format_memory(memory),
        app.sort.label()
    );
    let width = (summary.chars().count() as u16).min(area.width);
    // Only draw the summary when it will not cover the tabs.
    if area.width >= width + 52 {
        let right = Rect {
            x: area.right() - width,
            width,
            ..area
        };
        frame.render_widget(Line::styled(summary, dim()), right);
    }
}

fn draw_table(frame: &mut Frame, app: &mut App, area: Rect) {
    let heading = |label: &str, sort: Sort| {
        if app.sort == sort {
            format!("{label} ▾")
        } else {
            label.to_string()
        }
    };
    let right = |text: String| Cell::from(Line::from(text).right_aligned());

    let header = Row::new(vec![
        Cell::from(heading("NAME", Sort::Name)),
        right("PID".into()),
        right("PROCS".into()),
        right(heading("CPU%", Sort::Cpu)),
        right(heading("MEM", Sort::Memory)),
        Cell::from(heading("PORTS", Sort::Port)),
    ])
    .style(Style::new().fg(ACCENT).bold());

    let rows: Vec<Row> = app
        .rows
        .iter()
        .map(|row| {
            let cpu_style = match row.cpu {
                c if c >= 80.0 => Style::new().fg(Color::Red),
                c if c >= 25.0 => Style::new().fg(Color::Yellow),
                c if c < 0.1 => dim(),
                _ => Style::new(),
            };
            let count = if row.pids.len() > 1 {
                row.pids.len().to_string()
            } else {
                String::new()
            };
            Row::new(vec![
                Cell::from(row.name.clone()),
                right(row.pid.to_string()).style(dim()),
                right(count).style(dim()),
                right(format!("{:.1}", row.cpu)).style(cpu_style),
                right(format_memory(row.rss_kb)),
                Cell::from(format_ports(&row.ports, 3)).style(Style::new().fg(Color::Green)),
            ])
        })
        .collect();

    let mut title = String::new();
    if app.filtering || !app.filter.is_empty() {
        title = format!(" /{}{} ", app.filter, if app.filtering { "█" } else { "" });
    }
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(dim())
        .title(Line::styled(title, Style::new().fg(Color::Yellow).bold()));

    let inner = block.inner(area);
    let empty = app.rows.is_empty();

    let table = Table::new(
        rows,
        [
            Constraint::Fill(3),
            Constraint::Length(7),
            Constraint::Length(5),
            Constraint::Length(6),
            Constraint::Length(7),
            Constraint::Fill(2),
        ],
    )
    .header(header)
    .column_spacing(2)
    .block(block)
    .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED))
    .highlight_symbol("▌ ");
    frame.render_stateful_widget(table, area, &mut app.table);

    if empty && inner.height > 2 {
        let message = if !app.loaded {
            "Scanning processes…"
        } else if !app.filter.is_empty() {
            "No matches. Press Esc to clear the filter."
        } else {
            "Nothing to show in this view. Press Tab for another."
        };
        let middle = Rect {
            y: inner.y + inner.height / 2,
            height: 1,
            ..inner
        };
        frame.render_widget(Line::styled(message, dim()).centered(), middle);
    }
}

fn draw_detail(frame: &mut Frame, app: &App, area: Rect) {
    if area.height == 0 {
        return;
    }
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(dim());
    let Some(row) = app.selected() else {
        frame.render_widget(block, area);
        return;
    };

    let field = |label: &str, value: String| {
        Line::from(vec![Span::styled(format!("{label:<6}"), dim()), Span::raw(value)])
    };
    let mut pids = row
        .pids
        .iter()
        .take(12)
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(" ");
    if row.pids.len() > 12 {
        pids.push_str(&format!(" +{}", row.pids.len() - 12));
    }
    let mut ports = if row.ports.is_empty() {
        "none listening".to_string()
    } else {
        format_ports(&row.ports, 10)
    };
    if row.connections > 0 {
        ports.push_str(&format!(" · {} open connections", row.connections));
    }

    let lines = vec![
        field("path", row.path.clone()),
        field("cmd", row.command.clone()),
        field("pids", pids),
        field("ports", ports),
    ];
    let title = Line::styled(format!(" {} ", row.name), Style::new().bold());
    frame.render_widget(Paragraph::new(lines).block(block.title(title)), area);
}

fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    let message = app
        .status
        .as_ref()
        .map(|(text, error)| (text.as_str(), *error))
        .or_else(|| app.snapshot.warning.as_deref().map(|w| (w, true)));

    if let Some((text, error)) = message {
        let color = if error { Color::Red } else { Color::Green };
        frame.render_widget(Line::styled(format!(" {text}"), Style::new().fg(color)), area);
        return;
    }

    let keys: &[(&str, &str)] = if app.filtering {
        &[("type", "to filter"), ("enter", "apply"), ("esc", "clear")]
    } else {
        &[
            ("↑↓", "move"),
            ("tab", "view"),
            ("/", "search"),
            ("s", "sort"),
            ("enter", "kill"),
            ("r", "refresh"),
            ("q", "quit"),
        ]
    };
    let mut spans = Vec::new();
    for (key, action) in keys {
        spans.push(Span::styled(format!(" {key}"), Style::new().fg(ACCENT).bold()));
        spans.push(Span::styled(format!(" {action} "), dim()));
    }
    frame.render_widget(Line::from(spans), area);
}

fn draw_confirm(frame: &mut Frame, app: &App) {
    let Some(confirm) = &app.confirm else { return };
    let area = frame.area();
    let width = 52.min(area.width);
    let height = 7.min(area.height);
    let popup = Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    };

    let choice = |key: &str, label: &str| {
        vec![
            Span::styled(format!("{key} "), Style::new().fg(ACCENT).bold()),
            Span::raw(format!("{label}   ")),
        ]
    };
    let mut choices = choice("y", "quit");
    choices.extend(choice("f", "force kill"));
    choices.extend(choice("n", "cancel"));

    let lines = vec![
        Line::from(format!("{} process(es), including children", confirm.count)),
        Line::default(),
        Line::from(choices),
    ];
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(Color::Red))
        .title(Line::styled(
            format!(" Kill {}? ", confirm.name),
            Style::new().bold(),
        ));

    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new(lines)
            .block(block)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true }),
        popup,
    );
}

fn format_memory(kb: u64) -> String {
    if kb >= 1_048_576 {
        format!("{:.1}G", kb as f64 / 1_048_576.0)
    } else if kb >= 1024 {
        format!("{:.0}M", kb as f64 / 1024.0)
    } else {
        format!("{kb}K")
    }
}

/// Port numbers only, with `/udp` marking UDP, truncated after `limit`.
fn format_ports(ports: &[Port], limit: usize) -> String {
    let mut text = ports
        .iter()
        .take(limit)
        .map(|p| {
            if p.protocol == "UDP" {
                format!("{}/udp", p.number)
            } else {
                p.number.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(" ");
    if ports.len() > limit {
        text.push_str(&format!(" +{}", ports.len() - limit));
    }
    text
}
