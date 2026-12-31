use crate::harvest::soulseek::{
    port_test::{self, PortResult},
    SharePolicy, ShareSettings, SharingSnapshot, SlskdBackend, SoulseekBackendKind,
    SoulseekOrchestrator,
};
use crate::ui::keybinds_modal::rect_contains;
use crate::ui::theme::ThemePalette;
use crossterm::event::KeyCode;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use soulseek_rs::UploadStatus;
use std::net::IpAddr;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

enum Command {
    Apply(ShareSettings),
    Refresh,
    Snapshot(bool),
    Test(Connection),
}

enum Event {
    Applied(Result<(), String>),
    Refreshed(Result<(), String>),
    Snapshot(Result<Box<SharingSnapshot>, String>),
    Tested(Connection, PortResult, SystemTime),
}

#[derive(Clone, PartialEq, Eq)]
struct Connection {
    session: u64,
    backend: SoulseekBackendKind,
    port: u16,
    route: Option<IpAddr>,
}

struct Worker {
    tx: mpsc::Sender<Command>,
    rx: mpsc::Receiver<Event>,
}

impl Worker {
    fn start() -> Self {
        let (tx, commands) = mpsc::channel();
        let (events, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
            else {
                return;
            };
            let orch = SoulseekOrchestrator::global();
            while let Ok(command) = commands.recv() {
                let event = match command {
                    Command::Apply(settings) => Event::Applied(
                        runtime
                            .block_on(orch.apply_share_settings(settings))
                            .map_err(|e| e.to_string()),
                    ),
                    Command::Refresh => Event::Refreshed(
                        runtime
                            .block_on(orch.trigger_shares_scan())
                            .map_err(|e| e.to_string()),
                    ),
                    Command::Snapshot(preview) => {
                        let result = runtime
                            .block_on(orch.sharing_snapshot(preview))
                            .map(Box::new)
                            .map_err(|e| e.to_string());
                        Event::Snapshot(result)
                    }
                    Command::Test(connection) => {
                        let events = events.clone();
                        runtime.spawn(async move {
                            let result = port_test::check(connection.port).await;
                            let _ =
                                events.send(Event::Tested(connection, result, SystemTime::now()));
                        });
                        continue;
                    }
                };
                if events.send(event).is_err() {
                    break;
                }
            }
        });
        Self { tx, rx }
    }
}

#[derive(Clone, Copy)]
enum Setting {
    Port,
    UploadLimit,
}

#[derive(Default)]
pub(super) struct SharingPanel {
    worker: Option<Worker>,
    pending: usize,
    desired: Option<ShareSettings>,
    applying_error: Option<String>,
    refreshing: bool,
    polling: bool,
    next_poll: Option<Instant>,
    snapshot: SharingSnapshot,
    connection: Option<Connection>,
    checking: bool,
    tested: Option<(PortResult, SystemTime)>,
    preview: bool,
    input: Option<(Setting, String)>,
    offset: usize,
    horizontal: usize,
    page: usize,
    buttons: Vec<(Rect, KeyCode)>,
    pub(super) account_toggle: Rect,
}

impl SharingPanel {
    pub fn settings(&self) -> ShareSettings {
        self.desired
            .clone()
            .unwrap_or_else(|| SoulseekOrchestrator::global().share_settings())
    }

    fn send(&mut self, command: Command) {
        let worker = self.worker.get_or_insert_with(Worker::start);
        if worker.tx.send(command).is_err() {
            self.failed_worker();
        }
    }

    fn failed_worker(&mut self) {
        self.worker = None;
        self.pending = 0;
        self.desired = None;
        self.refreshing = false;
        self.checking = false;
        self.polling = false;
        self.applying_error = Some("Sharing worker stopped".to_string());
    }

    pub fn poll(&mut self, visible: bool) {
        while let Some(worker) = &self.worker {
            match worker.rx.try_recv() {
                Ok(event) => self.receive(event),
                Err(mpsc::TryRecvError::Empty) => break,
                Err(mpsc::TryRecvError::Disconnected) => {
                    self.failed_worker();
                    break;
                }
            }
        }
        if self
            .connection
            .as_ref()
            .is_some_and(|c| c.session != SoulseekOrchestrator::global().sharing_session())
        {
            self.tested = None;
            self.checking = false;
            self.connection = None;
            self.snapshot = SharingSnapshot::default();
            self.next_poll = None;
        }
        if !visible {
            if self.pending == 0 && !self.refreshing && !self.checking {
                self.worker = None;
                self.polling = false;
                self.next_poll = None;
            }
            return;
        }
        if !self.polling && self.next_poll.is_none_or(|next| next <= Instant::now()) {
            self.polling = true;
            self.next_poll = Some(Instant::now() + Duration::from_secs(1));
            self.send(Command::Snapshot(self.preview));
        }
    }

    fn receive(&mut self, event: Event) {
        match event {
            Event::Applied(result) => {
                self.pending = self.pending.saturating_sub(1);
                if self.pending == 0 {
                    self.desired = None;
                    self.applying_error = result.err();
                    self.next_poll = None;
                }
            }
            Event::Refreshed(result) => {
                self.refreshing = false;
                self.applying_error = result.err();
                self.next_poll = None;
            }
            Event::Snapshot(result) => {
                self.polling = false;
                let report = match result {
                    Ok(report) => *report,
                    Err(message) => SharingSnapshot {
                        error: Some(message),
                        ..Default::default()
                    },
                };
                let connection = report
                    .port
                    .filter(|_| report.online)
                    .map(|port| Connection {
                        session: report.session,
                        backend: report.backend,
                        port,
                        route: report.local_route,
                    });
                if self.connection != connection {
                    self.connection = connection;
                    self.tested = None;
                    self.checking = false;
                    self.offset = 0;
                }
                self.snapshot = report;
            }
            Event::Tested(connection, result, time) => {
                if self.connection.as_ref() == Some(&connection)
                    && SoulseekOrchestrator::global().sharing_session() == connection.session
                    && port_test::local_route() == connection.route
                {
                    self.tested = Some((result, time));
                    self.checking = false;
                    self.next_poll = None;
                } else if self.connection.as_ref() == Some(&connection) {
                    self.checking = false;
                    self.tested = None;
                    self.next_poll = None;
                }
            }
        }
    }

    pub fn open(&mut self) {
        self.preview = false;
        self.input = None;
        self.offset = 0;
        self.horizontal = 0;
        self.next_poll = None;
        self.buttons.clear();
    }

    fn apply(&mut self, settings: ShareSettings) {
        self.pending += 1;
        self.desired = Some(settings.clone());
        self.applying_error = None;
        self.send(Command::Apply(settings));
    }

    pub fn toggle(&mut self) {
        if self.external() {
            return;
        }
        let mut settings = self.settings();
        settings.toggle();
        self.apply(settings);
    }

    pub(super) fn external(&self) -> bool {
        SoulseekOrchestrator::global().active_backend_kind() == SoulseekBackendKind::Slskd
            && SlskdBackend::has_external_env_config()
    }

    fn native(&self) -> bool {
        SoulseekOrchestrator::global().active_backend_kind() == SoulseekBackendKind::Native
    }

    fn can_refresh(&self) -> bool {
        self.snapshot.online && self.settings().policy.is_polite() && !self.external()
    }

    pub fn click(&self, col: u16, row: u16) -> Option<KeyCode> {
        self.buttons
            .iter()
            .find(|(rect, _)| rect_contains(*rect, col, row))
            .map(|(_, key)| *key)
    }

    /// Returns true when the account manager should take focus.
    pub fn key(&mut self, code: KeyCode) -> bool {
        if let Some((setting, input)) = self.input.as_mut() {
            match code {
                KeyCode::Esc => {
                    self.input = None;
                    self.applying_error = None;
                }
                KeyCode::Backspace => {
                    input.pop();
                }
                KeyCode::Char(c) if c.is_ascii_digit() && input.len() < 7 => input.push(c),
                KeyCode::Enter => {
                    let value = (*setting, input.parse::<u32>());
                    let mut settings = self.settings();
                    match value {
                        (Setting::Port, Ok(port @ 1024..=65535)) => {
                            settings.preferred_port = port as u16;
                        }
                        (
                            Setting::UploadLimit,
                            Ok(rate @ 0..=ShareSettings::MAX_UPLOAD_KIB_PER_SEC),
                        ) => {
                            settings.upload_kib_per_sec = rate;
                        }
                        _ => {
                            self.applying_error =
                                Some("Enter a value in the indicated range".into());
                            return false;
                        }
                    }
                    self.input = None;
                    self.apply(settings);
                }
                _ => {}
            }
            return false;
        }
        match code {
            KeyCode::Esc if self.preview => self.open(),
            KeyCode::Esc | KeyCode::Char('h' | 'H') => {
                self.open();
                return true;
            }
            KeyCode::Char('s' | 'S') => self.toggle(),
            KeyCode::Char('r' | 'R') if self.can_refresh() && !self.refreshing => {
                self.refreshing = true;
                self.applying_error = None;
                self.send(Command::Refresh);
            }
            KeyCode::Char('b' | 'B') if self.snapshot.online => {
                self.preview = !self.preview;
                self.offset = 0;
                self.horizontal = 0;
                self.next_poll = None;
            }
            KeyCode::Char('t' | 'T') if !self.checking => {
                if let Some(connection) = self.connection.clone() {
                    self.checking = true;
                    self.send(Command::Test(connection));
                }
            }
            KeyCode::Char(c @ ('p' | 'P' | 'l' | 'L')) if self.native() => {
                let setting = if c.eq_ignore_ascii_case(&'p') {
                    Setting::Port
                } else {
                    Setting::UploadLimit
                };
                self.input = Some((setting, String::new()));
                self.applying_error = None;
            }
            KeyCode::Char(c @ ('+' | '=' | '-')) if self.native() => {
                let mut settings = self.settings();
                let slots = if c == '-' {
                    settings.slots.saturating_sub(1)
                } else {
                    settings.slots + 1
                };
                settings.set_slots(slots);
                if settings != self.settings() {
                    self.apply(settings);
                }
            }
            KeyCode::Up | KeyCode::Char('k') => self.offset = self.offset.saturating_sub(1),
            KeyCode::Down | KeyCode::Char('j') => self.offset = self.offset.saturating_add(1),
            KeyCode::PageUp => self.offset = self.offset.saturating_sub(self.page),
            KeyCode::PageDown => self.offset = self.offset.saturating_add(self.page),
            KeyCode::Home => self.offset = 0,
            KeyCode::End => self.offset = usize::MAX,
            KeyCode::Left => self.horizontal = self.horizontal.saturating_sub(12),
            KeyCode::Right => self.horizontal = self.horizontal.saturating_add(12),
            _ => {}
        }
        false
    }

    pub(super) fn activity(&self) -> String {
        let Some(uploads) = self.snapshot.uploads.as_ref() else {
            return if self.polling {
                "Checking active uploads…".into()
            } else {
                "Uploads unavailable".into()
            };
        };
        let active = uploads
            .iter()
            .filter(|u| u.status == UploadStatus::InProgress)
            .count();
        let waiting = uploads
            .iter()
            .filter(|u| matches!(u.status, UploadStatus::Queued(_)))
            .count();
        let speed = uploads
            .iter()
            .filter(|u| u.status == UploadStatus::InProgress)
            .map(|u| u.speed_bytes_per_sec)
            .sum::<f64>();
        format!(
            "{active} sending · {waiting} waiting · {}/s",
            size(speed as u64)
        )
    }

    pub fn summary(&self) -> String {
        let settings = self.settings();
        let policy = if self.external() {
            "slskd"
        } else if settings.policy.is_polite() {
            "Polite"
        } else {
            "Off"
        };
        let count = self
            .snapshot
            .counts
            .map(|(_, files)| format!("{files} files"))
            .unwrap_or_else(|| "Index unavailable".into());
        let port = self
            .snapshot
            .port
            .map(|p| format!("TCP {p}"))
            .unwrap_or_else(|| "Port unavailable".into());
        if !self.snapshot.online {
            return format!("{policy} · Offline");
        }
        let slots = self
            .snapshot
            .slots
            .map(|n| format!("{n} slots · "))
            .unwrap_or_default();
        format!("{policy} · {count} · {slots}{port} · {}", self.activity())
    }

    pub fn status(&self) -> String {
        if self.pending > 0 {
            return " Applying sharing settings…".into();
        }
        if self.refreshing || self.snapshot.scanning {
            return " Scanning shared files…".into();
        }
        if let Some(error) = self
            .applying_error
            .as_ref()
            .or(self.snapshot.error.as_ref())
        {
            return format!(" {error}");
        }
        if self.external() {
            return " External slskd manages shares".into();
        }
        if let SharePolicy::Polite { dir, .. } = self.settings().policy {
            if self.snapshot.online && self.snapshot.folders.is_empty() && !dir.is_dir() {
                return format!(" Missing folder {}", dir.display());
            }
        }
        if !self.snapshot.online {
            return " Settings apply at sign-in".into();
        }
        match &self.snapshot.effective {
            Some(SharePolicy::Off) if self.snapshot.occupied > 0 => {
                " Off · Active uploads finishing".into()
            }
            Some(SharePolicy::Off) => " Off · Download only".into(),
            Some(SharePolicy::Polite { .. })
                if self.snapshot.counts.is_some_and(|(_, n)| n == 0) =>
            {
                " Polite · Empty share".into()
            }
            Some(SharePolicy::Polite { .. }) => " Polite · Sharing active".into(),
            None => " Active sharing mode unavailable".into(),
        }
    }

    fn reachability(&self) -> String {
        if self.checking {
            return "Checking…".into();
        }
        let Some((result, time)) = self.tested else {
            return "Untested".into();
        };
        let label = match result {
            PortResult::Reachable => "Reachable",
            PortResult::Closed => "Closed",
            PortResult::TimedOut => "Timed out",
            PortResult::Unavailable => "Test unavailable",
        };
        let hint = if matches!(result, PortResult::Closed | PortResult::TimedOut) {
            " · Check firewall and forwarding"
        } else {
            ""
        };
        format!("{label} · {}{hint}", clock(time))
    }

    fn button(
        &mut self,
        frame: &mut Frame,
        row: Rect,
        label: &str,
        key: KeyCode,
        color: Color,
    ) -> Rect {
        let width = (label.len() as u16).min(row.width);
        let rect = Rect::new(row.x, row.y, width, row.height);
        if width > 0 && row.height > 0 {
            self.buttons.push((rect, key));
            frame.render_widget(
                Paragraph::new(label).style(Style::default().fg(color)),
                rect,
            );
        }
        Rect::new(
            rect.right(),
            row.y,
            row.width.saturating_sub(width),
            row.height,
        )
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, palette: &ThemePalette) {
        self.buttons.clear();
        let settings = self.settings();
        let report = &self.snapshot;
        let title = format!(
            " Sharing · {} · {} ",
            report.backend,
            report.username.as_deref().unwrap_or("Offline")
        );
        let block = Block::default()
            .title(title)
            .borders(Borders::ALL)
            .border_style(Style::default().fg(palette.accent));
        let inner = block.inner(area);
        frame.render_widget(block, area);
        if inner.height < 5 || inner.width == 0 {
            return;
        }
        let row = |index: u16| {
            Rect::new(
                inner.x,
                inner.y + index.min(inner.height - 1),
                inner.width,
                u16::from(index < inner.height),
            )
        };
        let text = |frame: &mut Frame, rect: Rect, content: String| {
            frame.render_widget(Paragraph::new(content), rect);
        };
        let color = palette.accent;
        let footer = row(inner.height - 1);
        if let Some((setting, input)) = &self.input {
            let (label, help) = match setting {
                Setting::Port => (
                    "Preferred TCP port",
                    "Enter 1024–65535. Reconnect to apply.",
                ),
                Setting::UploadLimit => (
                    "Total upload limit (KiB/s)",
                    "Enter 0–1000000. Zero means unlimited.",
                ),
            };
            text(frame, row(0), format!(" {label}  {input}_"));
            text(frame, row(1), format!(" {help}"));
            text(frame, row(2), self.status());
            let rest = self.button(frame, footer, " [Enter] Save ", KeyCode::Enter, color);
            self.button(frame, rest, " [Esc] Cancel ", KeyCode::Esc, color);
            return;
        }
        let compact = inner.width < 60;
        let mut controls = self.button(
            frame,
            row(0),
            if compact { " [Esc] " } else { " [Esc] Back " },
            KeyCode::Esc,
            color,
        );
        if !self.external() {
            controls = self.button(
                frame,
                controls,
                if compact {
                    " [S] Toggle "
                } else {
                    " [S] Polite / Off "
                },
                KeyCode::Char('s'),
                color,
            );
        }
        if self.can_refresh() {
            controls = self.button(
                frame,
                controls,
                if compact {
                    " [R] Scan "
                } else {
                    " [R] Refresh "
                },
                KeyCode::Char('r'),
                color,
            );
        }
        if self.snapshot.online {
            self.button(
                frame,
                controls,
                if self.preview {
                    " [B] Uploads "
                } else {
                    " [B] Files "
                },
                KeyCode::Char('b'),
                color,
            );
        }
        let folder = if self.snapshot.folders.is_empty() {
            match &settings.policy {
                SharePolicy::Polite { dir, .. } => format!("Requested folder  {}", dir.display()),
                SharePolicy::Off => "Download only".into(),
            }
        } else {
            format!("Folder  {}", self.snapshot.folders.join(" · "))
        };
        let counts = self
            .snapshot
            .counts
            .map(|(dirs, files)| format!("{files} files · {dirs} folders"))
            .unwrap_or_else(|| "Index unavailable".into());
        let last = self
            .snapshot
            .last_scan
            .map(|t| format!(" · Last scan {}", clock(t)))
            .unwrap_or_default();
        let status = self.status();
        let requested = if settings.policy.is_polite() {
            "Polite"
        } else {
            "Off"
        };
        let mode_line = if self.external() {
            status
        } else {
            format!(" Requested {requested} · {}", status.trim())
        };
        text(frame, row(1), mode_line);
        text(frame, row(2), format!(" {folder}"));
        text(frame, row(3), format!(" {counts}{last}"));
        let mut incoming = row(4);
        if self.native() {
            incoming = self.button(frame, incoming, " [P] Port ", KeyCode::Char('p'), color);
        }
        if self.connection.is_some() {
            incoming = self.button(frame, incoming, " [T] Test ", KeyCode::Char('t'), color);
        }
        let listener = match self.snapshot.local_listener {
            Some(true) => "listening",
            Some(false) => "local check failed",
            None => "unavailable",
        };
        let bound = self
            .snapshot
            .port
            .map(|p| format!("TCP {p} · {listener}"))
            .unwrap_or_else(|| "Offline".into());
        let stacked = inner.width < 85;
        text(
            frame,
            incoming,
            if stacked {
                bound
            } else {
                format!("{bound} · {}", self.reachability())
            },
        );
        let preferred = if self.native() {
            let note = if self
                .snapshot
                .preferred_port
                .is_some_and(|p| p != settings.preferred_port)
            {
                " · Reconnect to apply"
            } else if self
                .snapshot
                .port
                .is_some_and(|p| p != settings.preferred_port)
            {
                " · Preferred port busy"
            } else {
                ""
            };
            format!(" Preferred TCP {}{note}", settings.preferred_port)
        } else {
            " slskd peer port".into()
        };
        let mut top = 5;
        if stacked && self.connection.is_some() {
            text(frame, row(top), format!(" {}", self.reachability()));
            top += 1;
        }
        text(frame, row(top), preferred);
        top += 1;
        if self.connection.is_some() {
            if compact {
                text(frame, row(top), " Test sends public IP + port to".into());
                top += 1;
                text(frame, row(top), " www.slsknet.org/porttest.php".into());
            } else {
                text(
                    frame,
                    row(top),
                    " Test sends public IP + port to www.slsknet.org/porttest.php".into(),
                );
            }
            top += 1;
        }
        if self.native() {
            let limit = self.button(frame, row(top), " [L] Limit ", KeyCode::Char('l'), color);
            let rate = if self.snapshot.online {
                self.snapshot.upload_kib_per_sec
            } else {
                Some(settings.upload_kib_per_sec)
            };
            let label = match rate {
                None => "Unavailable".into(),
                Some(0) => "Unlimited".into(),
                Some(rate) => format!("{rate} KiB/s total"),
            };
            text(frame, limit, label);
            top += 1;
        }
        let mut slots = row(top);
        if self.native() {
            slots = self.button(frame, slots, " [-] ", KeyCode::Char('-'), color);
            slots = self.button(frame, slots, " [+] ", KeyCode::Char('+'), color);
        }
        let capacity = if self.native() && !settings.policy.is_polite() {
            format!("{} slots for Polite", settings.slots)
        } else if self.snapshot.online {
            self.snapshot
                .slots
                .map(|n| format!("{} of {n} slots in use", self.snapshot.occupied))
                .unwrap_or_else(|| "Slots unavailable".into())
        } else {
            format!("{} configured slots", settings.slots)
        };
        if stacked {
            text(frame, slots, capacity);
            top += 1;
            text(frame, row(top), format!(" {}", self.activity()));
        } else {
            text(frame, slots, format!("{capacity} · {}", self.activity()));
        }
        top += 1;
        if self.preview {
            text(frame, row(top), " Shared files".into());
        } else {
            text(
                frame,
                row(top),
                " Uploads · Peer / File / Progress / Rate / Status".into(),
            );
        }
        top += 1;
        self.page = inner.height.saturating_sub(top + 1) as usize;
        let total = if self.preview {
            self.snapshot.files.as_ref().map_or(0, |files| files.len())
        } else {
            self.snapshot
                .uploads
                .as_ref()
                .map_or(0, |uploads| uploads.len())
        };
        self.offset = self.offset.min(total.saturating_sub(self.page));
        if total == 0 && self.page > 0 {
            let empty = if self.preview && self.snapshot.error.is_some() {
                "File listing unavailable"
            } else if self.preview && self.snapshot.files.is_none() {
                "Loading file list…"
            } else if self.preview {
                "No shared files"
            } else if self.snapshot.uploads.is_none() {
                "Upload activity unavailable"
            } else {
                "No uploads this session"
            };
            text(frame, row(top), format!(" {empty}"));
        }
        for index in self.offset..total.min(self.offset + self.page) {
            let content = if self.preview {
                self.snapshot.files.as_ref().unwrap()[index].clone()
            } else {
                upload_row(&self.snapshot.uploads.as_ref().unwrap()[index])
            };
            let overflow = content
                .chars()
                .count()
                .saturating_sub(inner.width.saturating_sub(1) as usize);
            let visible = content
                .chars()
                .skip(self.horizontal.min(overflow))
                .collect::<String>();
            text(
                frame,
                row(top + (index - self.offset) as u16),
                format!(" {visible}"),
            );
        }
        text(
            frame,
            footer,
            format!(
                " {} of {total}  ·  ↑↓ Scroll  ·  ←→ Pan",
                (self.offset + self.page).min(total)
            ),
        );
    }
}

fn clock(time: SystemTime) -> String {
    let seconds = time
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    format!(
        "{:02}:{:02}:{:02} UTC",
        seconds / 3600 % 24,
        seconds / 60 % 60,
        seconds % 60
    )
}

fn size(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MiB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KiB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn upload_row(upload: &soulseek_rs::UploadInfo) -> String {
    let status = match &upload.status {
        UploadStatus::Queued(0) => "Waiting".into(),
        UploadStatus::Queued(n) => format!("Waiting #{n}"),
        UploadStatus::InProgress => "Sending".into(),
        UploadStatus::Completed => "Complete".into(),
        UploadStatus::Cancelled => "Cancelled".into(),
        UploadStatus::Failed(reason) => format!("Failed · {reason}"),
    };
    let leaf = upload
        .filename
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default();
    format!(
        "{} · {} · {} / {} · {}/s · {}",
        upload.username,
        leaf,
        size(upload.bytes_sent),
        size(upload.size),
        size(upload.speed_bytes_per_sec as u64),
        status
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soulseek_limit_editor_validates_and_sends_total_kib_per_second() {
        let (tx, commands) = mpsc::channel();
        let (_events, rx) = mpsc::channel();
        let mut panel = SharingPanel {
            worker: Some(Worker { tx, rx }),
            desired: Some(ShareSettings::default()),
            ..Default::default()
        };
        panel.key(KeyCode::Char('l'));
        for c in "1000001".chars() {
            panel.key(KeyCode::Char(c));
        }
        panel.key(KeyCode::Enter);
        assert!(panel.applying_error.is_some());
        assert!(commands.try_recv().is_err());
        panel.key(KeyCode::Esc);
        for value in ["384", "0"] {
            panel.key(KeyCode::Char('l'));
            for c in value.chars() {
                panel.key(KeyCode::Char(c));
            }
            panel.key(KeyCode::Enter);
            let Command::Apply(settings) = commands.try_recv().unwrap() else {
                panic!("Expected sharing settings");
            };
            assert_eq!(settings.upload_kib_per_sec.to_string(), value);
        }
    }
}
