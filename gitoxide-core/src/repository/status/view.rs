use std::{
    borrow::Cow,
    io::{self, Write},
};

use crossterm::{
    ExecutableCommand, QueueableCommand,
    cursor::MoveTo,
    terminal::{Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};

pub(crate) type TerminalSize = (usize, usize);

#[derive(Default, PartialEq, Eq)]
pub(crate) struct Frame {
    rows: Vec<Row>,
    pub summary: Option<String>,
}

#[derive(PartialEq, Eq)]
enum Row {
    Heading(String),
    Detail { text: String, marker: Option<String> },
}

impl Frame {
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    pub fn heading(&mut self, text: impl Into<String>) {
        self.rows.push(Row::Heading(text.into()));
    }

    pub fn detail(&mut self, text: impl Into<String>, marker: Option<String>) {
        self.rows.push(Row::Detail {
            text: text.into(),
            marker,
        });
    }
}

impl From<&str> for Frame {
    fn from(text: &str) -> Self {
        let mut frame = Self::default();
        frame.heading(text);
        frame
    }
}

impl std::fmt::Display for Frame {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for row in &self.rows {
            match row {
                Row::Heading(text) => writeln!(f, "{text}")?,
                Row::Detail { text, marker } => writeln!(f, "{text}{}", marker.as_deref().unwrap_or_default())?,
            }
        }
        Ok(())
    }
}

pub(crate) struct View<W: Write> {
    pub out: W,
    body: Frame,
    size: Option<TerminalSize>,
    alternate_screen: bool,
}

impl<W: Write> View<W> {
    pub(crate) fn new(out: W) -> Self {
        Self {
            out,
            body: Frame::default(),
            size: None,
            alternate_screen: false,
        }
    }

    pub(crate) fn finish(&mut self) -> io::Result<()> {
        if self.alternate_screen {
            self.out.execute(LeaveAlternateScreen)?;
            self.alternate_screen = false;
        }
        Ok(())
    }

    pub(crate) fn invalidate(&mut self) {
        if self.alternate_screen {
            self.size = None;
        }
    }

    pub(crate) fn update(&mut self, next: Option<Frame>, size: Option<TerminalSize>) -> io::Result<()> {
        let changed = next
            .as_ref()
            .is_some_and(|body| body.rows != self.body.rows || (size.is_some() && body.summary != self.body.summary));
        if !changed && self.size == size && self.alternate_screen == size.is_some() {
            return Ok(());
        }
        let first = self.body.is_empty() || self.alternate_screen;
        if let Some(body) = next {
            self.body = body;
        }
        self.size = size;
        if let Some((width, height)) = size {
            if !self.alternate_screen {
                self.alternate_screen = true;
                self.out.queue(EnterAlternateScreen)?;
            }
            let frame = self.render(width, height)?;
            self.out.queue(Clear(ClearType::All))?.queue(MoveTo(0, 0))?;
            self.out.write_all(&frame)?;
        } else {
            self.finish()?;
            if !first {
                writeln!(self.out)?;
            }
            write!(self.out, "{}", self.body)?;
        }
        self.out.flush()
    }

    fn render(&self, width: usize, height: usize) -> io::Result<Vec<u8>> {
        let max_rows = height.saturating_sub(1);
        let mut reserved = self.reserve_rows(max_rows).into_iter().peekable();
        let mut frame = Vec::new();
        let mut rows = 0;
        for (index, row) in self.body.rows.iter().enumerate() {
            if rows == max_rows {
                break;
            }
            if reserved.next_if(|row| *row == index).is_none() && rows + reserved.len() == max_rows {
                continue;
            }
            let line = match row {
                Row::Heading(text) => fit(text, width),
                Row::Detail { text, marker } => fit_row(text, width, marker.as_deref()),
            };
            write!(frame, "{line}\r\n")?;
            rows += 1;
        }
        let hidden = self.body.rows.len() - rows;
        let more = if hidden == 0 {
            String::new()
        } else {
            format!("+{hidden} more · ")
        };
        let summary = self.body.summary.as_deref().unwrap_or("Watching");
        write!(frame, "{}", fit(&format!("{more}{summary} · Ctrl-C to stop"), width))?;
        Ok(frame)
    }

    fn reserve_rows(&self, max_rows: usize) -> Vec<usize> {
        let mut headings = Vec::new();
        let mut details = Vec::new();
        let mut additional_markers = Vec::new();
        let mut first_detail = None;
        // Keep one detail per checkout when possible, preferring a file that has an update marker.
        for (index, row) in self.body.rows.iter().enumerate() {
            if matches!(row, Row::Heading(_)) {
                details.extend(first_detail.take().map(|(index, _)| index));
                headings.push(index);
            } else if matches!(row, Row::Detail { marker: Some(_), .. }) {
                if first_detail.is_some_and(|(_, marked)| marked) {
                    additional_markers.push(index);
                } else {
                    first_detail = Some((index, true));
                }
            } else {
                first_detail.get_or_insert((index, false));
            }
        }
        details.extend(first_detail.map(|(index, _)| index));
        let mut reserved: Vec<_> = headings
            .into_iter()
            .chain(details)
            .chain(additional_markers)
            .take(max_rows)
            .collect();
        reserved.sort_unstable();
        reserved
    }
}

impl<W: Write> Drop for View<W> {
    fn drop(&mut self) {
        self.finish().ok();
    }
}

fn fit_row<'a>(text: &'a str, width: usize, marker: Option<&str>) -> Cow<'a, str> {
    let Some(marker) = marker else { return fit(text, width) };
    let path_width = width.saturating_sub(console::measure_text_width(marker));
    if path_width > 1 {
        format!("{}{marker}", fit(text, path_width)).into()
    } else {
        fit(text, width)
    }
}

// Avoid wrapping into a row we can't account for on the next redraw.
fn fit(line: &str, width: usize) -> Cow<'_, str> {
    if width < 2 {
        return "".into();
    }
    console::truncate_str(line, width - 1, "…")
}

#[cfg(test)]
mod tests {
    use super::{Frame, View};

    #[cfg(unix)]
    #[test]
    fn repaint_clears_the_alternate_screen_and_scope_exit_restores_it() -> gix::error::TestResult {
        let mut out = Vec::new();
        let mut view = View::new(&mut out);
        let size = Some((80, 3));
        let body = || {
            let mut frame = Frame::default();
            for text in ["  ? first", "  ? second", "  ? third"] {
                frame.detail(text, None);
            }
            frame
        };
        view.update(Some(body()), size)?;
        let first = String::from_utf8(std::mem::take(view.out))?;
        assert!(first.starts_with("\x1b[?1049h\x1b[2J\x1b[1;1H"), "enter once and clear");
        assert!(
            first.ends_with("  ? first\r\n  ? second\r\n+1 more · Watching · Ctrl-C to stop"),
            "the footer reserves one row and reports omitted paths"
        );
        view.update(Some(body()), size)?;
        assert!(view.out.is_empty(), "an unchanged display doesn't repaint");
        view.invalidate();
        view.update(None, size)?;
        assert!(
            view.out.starts_with(b"\x1b[2J\x1b[1;1H  ? first"),
            "a diagnostic redraws the cached snapshot from the top"
        );
        view.out.clear();
        view.update(Some("Working tree clean".into()), size)?;
        drop(view);
        assert_eq!(
            String::from_utf8(out)?,
            "\x1b[2J\x1b[1;1HWorking tree clean\r\nWatching · Ctrl-C to stop\x1b[?1049l",
            "a shorter view removes old rows and dropping the view restores the main screen"
        );
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn resize_refits_the_last_snapshot_without_a_refresh() -> gix::error::TestResult {
        let mut view = View::new(Vec::new());
        view.update(Some("  ? 界界界".into()), Some((9, 5)))?;
        assert!(
            String::from_utf8_lossy(&view.out).contains("  ? 界…\r\n"),
            "wide characters don't wrap"
        );
        view.out.clear();
        view.update(None, Some((80, 5)))?;
        assert!(
            view.out.starts_with("\x1b[2J\x1b[1;1H  ? 界界界\r\n".as_bytes()),
            "resize clears the same alternate screen and refits the complete path"
        );
        view.out.clear();
        view.finish()?;
        assert_eq!(view.out, b"\x1b[?1049l", "finish restores the main screen once");
        Ok(())
    }

    #[test]
    fn redirected_output_ignores_footer_changes() -> gix::error::TestResult {
        let mut view = View::new(Vec::new());
        for count in [1, 2] {
            let mut frame = Frame::from("Working trees clean");
            frame.summary = Some(format!("0 dirty · {count} worktrees"));
            view.update(Some(frame), None)?;
        }
        assert_eq!(
            view.out, b"Working trees clean\n",
            "only visible changes produce a snapshot"
        );
        Ok(())
    }

    #[test]
    fn colored_status_codes_do_not_affect_terminal_width() {
        use super::fit;

        let line = "\x1b[31m  M\x1b[0m 界界界";
        assert_eq!(
            fit(line, 9),
            "\x1b[31m  M\x1b[0m 界…",
            "clipping preserves both the status color and its reset"
        );
        assert_eq!(
            fit(line, 11),
            line,
            "the complete line fits when the color sequences are ignored"
        );
        assert_eq!(
            console::strip_ansi_codes(&fit(line, 4)),
            "  …",
            "the ellipsis stays visible when the path cannot fit alongside the code"
        );
        assert_eq!(
            console::strip_ansi_codes(&fit(line, 2)),
            "…",
            "a very narrow terminal does not show a partial escape"
        );
    }

    #[test]
    fn clipping_a_path_leaves_its_update_visible() -> gix::error::TestResult {
        let mut view = View::new(Vec::new());
        let path = "\x1b[31m  M\x1b[0m very-long-filename";
        for counter in [" \x1b[36m\x1b[1m[9]\x1b[0m", " \x1b[36m\x1b[1m[10]\x1b[0m"] {
            view.body = Frame::default();
            view.body.detail(path, Some(counter.into()));
            assert!(
                String::from_utf8(view.render(16, 4)?)?.contains(&format!("…{counter}\r\n")),
                "the shortened path is followed by the complete, styled update number"
            );
        }
        assert!(
            String::from_utf8(view.render(6, 4)?)?
                .lines()
                .all(|line| console::measure_text_width(line) <= 5),
            "every row fits even if the terminal is too narrow for a counter"
        );
        Ok(())
    }

    #[test]
    fn terminal_keeps_details_for_each_checkout_and_prioritizes_marked_rows() -> gix::error::TestResult {
        let mut view = View::new(Vec::new());
        view.body.heading("primary  main");
        for text in ["  M first", "  M second", "  M third"] {
            view.body.detail(text, Some(" [1]".into()));
        }
        view.body.heading("other  main");
        view.body.detail("  M fourth", None);
        view.body.detail("  M fifth", Some(" [2]".into()));
        view.body.summary = Some("2 dirty · 2 worktrees · 1 repository".into());
        assert_eq!(
            String::from_utf8(view.render(80, 5)?)?.replace("\r\n", "\n"),
            "primary  main
  M first [1]
other  main
  M fifth [2]
+3 more · 2 dirty · 2 worktrees · 1 repository · Ctrl-C to stop",
            "one busy checkout cannot crowd out later headings or their latest updates"
        );
        assert_eq!(
            String::from_utf8(view.render(80, 3)?)?.replace("\r\n", "\n"),
            "primary  main
other  main
+5 more · 2 dirty · 2 worktrees · 1 repository · Ctrl-C to stop",
            "a short terminal still uses one viewport and reports hidden rows"
        );
        Ok(())
    }
}
