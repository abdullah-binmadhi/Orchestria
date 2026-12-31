//! Soulseek / Nicotine+ Account Discovery, Switcher & Candidate Modal for Orchestria.
//! Automatically scans the local device for saved Soulseek accounts, presents interactive
//! account switching, provides empty-state guidance for new users, and supports manual login.

use crate::harvest::nicotine::{
    score_candidate, DiscoveredAccount, NicotineCandidate, NicotineConfig,
};
use crate::harvest::slskd::SlskdClient;
use crate::harvest::soulseek::SoulseekOrchestrator;
use crate::ui::theme::ThemePalette;
use crossterm::event::KeyCode;
use ratatui::layout::{Alignment, Constraint, Direction, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use ratatui::Frame;
use std::sync::mpsc;

mod sharing;

const CONNECT_SPINNER_FRAMES: [&str; 4] = ["|", "/", "-", "\\"];

#[derive(Debug, Clone)]
pub enum SoulseekConnectEvent {
    Progress(String),
    Connected(DiscoveredAccount),
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NicotineModalView {
    Accounts,
    Sharing,
    ManualEntry,
    Candidates,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NicotineModalAction {
    Close,
    SubmitSearch(String),
    SelectCandidate(NicotineCandidate),
    SelectAccount(DiscoveredAccount),
    Logout,
    RemoveAccount(DiscoveredAccount),
    RestartDaemon,
}

#[derive(Debug, Clone, Default)]
pub struct NicotineModalHitboxes {
    pub modal_rect: Rect,
    pub account_rows: Vec<(Rect, usize)>,
    pub btn_sign_in: Rect,
    pub btn_logout: Rect,
    pub btn_remove: Rect,
    pub btn_sharing: Rect,
    pub btn_details: Rect,
    pub btn_manual: Rect,
    pub btn_scan: Rect,
    pub btn_close: Rect,
    pub manual_user_rect: Rect,
    pub manual_pass_rect: Rect,
    pub manual_submit_btn: Rect,
    pub manual_back_btn: Rect,
    pub candidate_rows: Vec<(Rect, usize)>,
}

pub struct NicotineModal {
    pub is_open: bool,
    pub view_mode: NicotineModalView,
    pub config: Option<NicotineConfig>,
    pub accounts: Vec<DiscoveredAccount>,
    pub selected_account_idx: usize,
    pub manual_username: String,
    pub manual_password: String,
    pub manual_field: usize, // 0: username, 1: password
    pub query_input: String,
    pub candidates: Vec<NicotineCandidate>,
    pub selected_idx: usize,
    pub status_msg: String,
    pub is_connecting: bool,
    pub connect_error: Option<String>,
    spinner_idx: usize,
    connect_rx: Option<mpsc::Receiver<SoulseekConnectEvent>>,
    pub hitboxes: NicotineModalHitboxes,
    sharing: sharing::SharingPanel,
}

impl NicotineModal {
    pub fn new() -> Self {
        let accounts = NicotineConfig::discover_all_accounts();
        let selected_account_idx = accounts.iter().position(|a| a.is_active).unwrap_or(0);
        let config = NicotineConfig::detect_local();
        let status_msg = if accounts.is_empty() {
            "No Soulseek accounts detected. Press [M] for manual setup.".to_string()
        } else {
            format!(
                "Discovered {} Soulseek account(s) on device.",
                accounts.len()
            )
        };

        Self {
            is_open: false,
            view_mode: NicotineModalView::Accounts,
            config,
            accounts,
            selected_account_idx,
            manual_username: String::new(),
            manual_password: String::new(),
            manual_field: 0,
            query_input: String::new(),
            candidates: Vec::new(),
            selected_idx: 0,
            status_msg,
            is_connecting: false,
            connect_error: None,
            spinner_idx: 0,
            connect_rx: None,
            hitboxes: NicotineModalHitboxes::default(),
            sharing: sharing::SharingPanel::default(),
        }
    }

    pub fn handle_click(
        &mut self,
        col: u16,
        row: u16,
        double_click: bool,
    ) -> Option<NicotineModalAction> {
        use crate::ui::keybinds_modal::rect_contains;
        if !self.is_open {
            return None;
        }
        let hb = self.hitboxes.clone();
        if !rect_contains(hb.modal_rect, col, row) {
            return self.handle_key(KeyCode::Esc);
        }

        match self.view_mode {
            NicotineModalView::Accounts => {
                for &(r, idx) in &hb.account_rows {
                    if rect_contains(r, col, row) {
                        self.selected_account_idx = idx;
                        if double_click {
                            return self.handle_key(KeyCode::Enter);
                        }
                        return None;
                    }
                }
                if rect_contains(hb.btn_sign_in, col, row) {
                    return self.handle_key(KeyCode::Enter);
                }
                if rect_contains(hb.btn_logout, col, row) {
                    return self.handle_key(KeyCode::Char('l'));
                }
                if rect_contains(hb.btn_remove, col, row) {
                    return self.handle_key(KeyCode::Char('x'));
                }
                if rect_contains(hb.btn_details, col, row) {
                    return self.handle_key(KeyCode::Char('h'));
                }
                if !self.sharing.external()
                    && (rect_contains(hb.btn_sharing, col, row)
                        || rect_contains(self.sharing.account_toggle, col, row))
                {
                    return self.handle_key(KeyCode::Char('s'));
                }
                if rect_contains(hb.btn_manual, col, row) {
                    return self.handle_key(KeyCode::Char('m'));
                }
                if rect_contains(hb.btn_scan, col, row) {
                    return self.handle_key(KeyCode::Char('r'));
                }
                if rect_contains(hb.btn_close, col, row) {
                    return self.handle_key(KeyCode::Esc);
                }
                None
            }
            NicotineModalView::Sharing => {
                if let Some(key) = self.sharing.click(col, row) {
                    return self.handle_key(key);
                }
                None
            }
            NicotineModalView::ManualEntry => {
                if rect_contains(hb.manual_user_rect, col, row) {
                    self.manual_field = 0;
                    return None;
                }
                if rect_contains(hb.manual_pass_rect, col, row) {
                    self.manual_field = 1;
                    return None;
                }
                if rect_contains(hb.manual_submit_btn, col, row) {
                    return self.handle_key(KeyCode::Enter);
                }
                if rect_contains(hb.manual_back_btn, col, row) {
                    return self.handle_key(KeyCode::Esc);
                }
                None
            }
            NicotineModalView::Candidates => {
                for &(r, idx) in &hb.candidate_rows {
                    if rect_contains(r, col, row) {
                        self.selected_idx = idx;
                        if double_click {
                            return self.handle_key(KeyCode::Enter);
                        }
                        return None;
                    }
                }
                None
            }
        }
    }

    /// Launches the asynchronous zero-config Soulseek connection & verification flow
    /// via `SoulseekOrchestrator` (Native engine primary with silent `slskd` fallback).
    pub fn start_connect(&mut self, acc: DiscoveredAccount) {
        let pass = acc.password.as_deref().unwrap_or("").trim().to_string();
        if pass.is_empty() {
            self.manual_username = acc.username;
            self.manual_password.clear();
            self.manual_field = 1;
            self.view_mode = NicotineModalView::ManualEntry;
            let msg = "Password required to connect to Soulseek.".to_string();
            self.connect_error = Some(msg.clone());
            self.status_msg = msg;
            return;
        }

        self.is_connecting = true;
        self.connect_error = None;
        self.status_msg = format!("Connecting to Soulseek as '{}'...", acc.username);

        let (tx, rx) = mpsc::channel();
        self.connect_rx = Some(rx);

        let username = acc.username.clone();
        std::thread::spawn(move || {
            match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => {
                    let tx_prog = tx.clone();
                    let res = rt.block_on(SoulseekOrchestrator::global().connect_and_verify(
                        &username,
                        &pass,
                        move |msg| {
                            let _ = tx_prog.send(SoulseekConnectEvent::Progress(msg));
                        },
                    ));
                    match res {
                        Ok(()) => {
                            let _ = tx.send(SoulseekConnectEvent::Connected(acc));
                        }
                        Err(e) => {
                            let _ = tx.send(SoulseekConnectEvent::Failed(e.to_string()));
                        }
                    }
                }
                Err(e) => {
                    let _ = tx.send(SoulseekConnectEvent::Failed(format!(
                        "Failed to initialize async runtime: {}",
                        e
                    )));
                }
            }
        });
    }

    pub(super) fn exit_activity(&self) -> String {
        self.sharing.activity()
    }

    /// Non-blocking poll invoked on each UI tick to receive live Soulseek connection progress.
    pub fn poll_connect_worker(&mut self) -> Option<NicotineModalAction> {
        self.poll_with_sharing(false)
    }

    pub(super) fn poll_with_sharing(&mut self, exit_sharing: bool) -> Option<NicotineModalAction> {
        self.sharing.poll(
            exit_sharing
                || self.is_open
                    && matches!(
                        self.view_mode,
                        NicotineModalView::Accounts | NicotineModalView::Sharing
                    ),
        );
        if self.is_connecting {
            self.spinner_idx = (self.spinner_idx + 1) % CONNECT_SPINNER_FRAMES.len();
        }

        let mut drained = Vec::new();
        let mut disconnected = false;
        if let Some(ref rx) = self.connect_rx {
            loop {
                match rx.try_recv() {
                    Ok(ev) => drained.push(ev),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.connect_rx = None;
            if self.is_connecting {
                self.is_connecting = false;
            }
        }

        let mut action = None;
        for ev in drained {
            match ev {
                SoulseekConnectEvent::Progress(msg) => {
                    self.status_msg = msg;
                }
                SoulseekConnectEvent::Connected(acc) => {
                    self.is_connecting = false;
                    self.connect_error = None;
                    self.connect_rx = None;
                    self.rescan();
                    self.status_msg = format!("Verified & connected as '{}'!", acc.username);
                    self.is_open = false;
                    action = Some(NicotineModalAction::SelectAccount(acc));
                }
                SoulseekConnectEvent::Failed(err) => {
                    self.is_connecting = false;
                    self.connect_rx = None;
                    self.connect_error = Some(err.clone());
                    self.status_msg = format!("Login failed: {}", err);
                }
            }
        }
        action
    }

    /// Opens the modal directly into the Account Discovery & Selection view, re-scanning local storage.
    pub fn open_accounts(&mut self) {
        self.rescan();
        self.is_open = true;
        self.view_mode = NicotineModalView::Accounts;
    }

    /// Re-scans all known configuration paths for saved Soulseek accounts.
    pub fn rescan(&mut self) {
        self.accounts = NicotineConfig::discover_all_accounts();
        self.selected_account_idx = self.accounts.iter().position(|a| a.is_active).unwrap_or(0);
        self.config = NicotineConfig::detect_local();
        self.status_msg = if self.accounts.is_empty() {
            "No Soulseek accounts detected. Press [M] for manual setup.".to_string()
        } else {
            format!(
                "Discovered {} Soulseek account(s) on device.",
                self.accounts.len()
            )
        };
    }

    pub fn open_with_query(&mut self, query: &str) {
        self.is_open = true;
        self.view_mode = NicotineModalView::Candidates;
        self.query_input = query.to_string();
        self.status_msg = format!("Ready to search for: {}", query);
    }

    pub fn set_candidates(&mut self, mut candidates: Vec<NicotineCandidate>) {
        for c in candidates.iter_mut() {
            c.score = score_candidate(c);
        }
        candidates.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        self.candidates = candidates;
        self.selected_idx = 0;
        self.view_mode = NicotineModalView::Candidates;
        self.status_msg = format!("Found {} lossless candidates", self.candidates.len());
    }

    pub fn handle_key(&mut self, code: KeyCode) -> Option<NicotineModalAction> {
        if !self.is_open {
            return None;
        }

        if self.is_connecting {
            if matches!(code, KeyCode::Esc) {
                self.is_connecting = false;
                self.connect_rx = None;
                self.status_msg = "Soulseek connection canceled.".to_string();
            }
            return None;
        }

        match self.view_mode {
            NicotineModalView::Accounts => match code {
                KeyCode::Esc => {
                    self.is_open = false;
                    Some(NicotineModalAction::Close)
                }
                KeyCode::Up => {
                    if !self.accounts.is_empty() {
                        self.selected_account_idx = if self.selected_account_idx == 0 {
                            self.accounts.len() - 1
                        } else {
                            self.selected_account_idx - 1
                        };
                    }
                    None
                }
                KeyCode::Down => {
                    if !self.accounts.is_empty() {
                        self.selected_account_idx =
                            (self.selected_account_idx + 1) % self.accounts.len();
                    }
                    None
                }
                KeyCode::Char('r') | KeyCode::Char('R') => {
                    self.rescan();
                    None
                }
                KeyCode::Char('d') | KeyCode::Char('D') | KeyCode::F(5) => {
                    Some(NicotineModalAction::RestartDaemon)
                }
                KeyCode::Char('l') | KeyCode::Char('L') => {
                    self.connect_error = None;
                    Some(NicotineModalAction::Logout)
                }
                KeyCode::Char('x') | KeyCode::Char('X') | KeyCode::Delete => {
                    if !self.accounts.is_empty() && self.selected_account_idx < self.accounts.len()
                    {
                        let selected = self.accounts[self.selected_account_idx].clone();
                        self.connect_error = None;
                        Some(NicotineModalAction::RemoveAccount(selected))
                    } else {
                        None
                    }
                }
                KeyCode::Char('m') | KeyCode::Char('M') => {
                    self.view_mode = NicotineModalView::ManualEntry;
                    self.manual_field = 0;
                    self.connect_error = None;
                    None
                }
                KeyCode::Char('h') | KeyCode::Char('H') => {
                    self.view_mode = NicotineModalView::Sharing;
                    self.sharing.open();
                    None
                }
                KeyCode::Char('s') | KeyCode::Char('S') => {
                    self.sharing.toggle();
                    None
                }
                KeyCode::Char('c') | KeyCode::Char('C') => {
                    self.view_mode = NicotineModalView::Candidates;
                    None
                }
                KeyCode::Enter => {
                    if !self.accounts.is_empty() && self.selected_account_idx < self.accounts.len()
                    {
                        let selected = self.accounts[self.selected_account_idx].clone();
                        self.start_connect(selected);
                        None
                    } else {
                        self.view_mode = NicotineModalView::ManualEntry;
                        self.manual_field = 0;
                        self.connect_error = None;
                        None
                    }
                }
                _ => None,
            },
            NicotineModalView::Sharing => {
                if self.sharing.key(code) {
                    self.view_mode = NicotineModalView::Accounts;
                }
                None
            }
            NicotineModalView::ManualEntry => match code {
                KeyCode::Esc => {
                    self.view_mode = NicotineModalView::Accounts;
                    self.connect_error = None;
                    None
                }
                KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down => {
                    self.manual_field = (self.manual_field + 1) % 2;
                    None
                }
                KeyCode::Enter => {
                    let u = self.manual_username.trim().to_string();
                    let p = self.manual_password.trim().to_string();
                    if u.is_empty() {
                        let msg = "Please enter a valid Soulseek username.".to_string();
                        self.connect_error = Some(msg.clone());
                        self.status_msg = msg;
                        None
                    } else if p.is_empty() {
                        self.manual_field = 1;
                        let msg = "Please enter your Soulseek password.".to_string();
                        self.connect_error = Some(msg.clone());
                        self.status_msg = msg;
                        None
                    } else {
                        let acc = DiscoveredAccount {
                            username: u,
                            password: Some(p),
                            source: "Manual Entry (Orchestria Managed)".to_string(),
                            config_path: Some(SlskdClient::canonical_config_path()),
                            is_active: true,
                        };
                        self.start_connect(acc);
                        None
                    }
                }
                KeyCode::Backspace => {
                    if self.manual_field == 0 {
                        self.manual_username.pop();
                    } else {
                        self.manual_password.pop();
                    }
                    None
                }
                KeyCode::Char(c) => {
                    if self.manual_field == 0 {
                        self.manual_username.push(c);
                    } else {
                        self.manual_password.push(c);
                    }
                    None
                }
                _ => None,
            },
            NicotineModalView::Candidates => match code {
                KeyCode::Esc => {
                    self.is_open = false;
                    Some(NicotineModalAction::Close)
                }
                KeyCode::Char('a') | KeyCode::Char('A') => {
                    self.view_mode = NicotineModalView::Accounts;
                    None
                }
                KeyCode::Up => {
                    if !self.candidates.is_empty() {
                        self.selected_idx = if self.selected_idx == 0 {
                            self.candidates.len() - 1
                        } else {
                            self.selected_idx - 1
                        };
                    }
                    None
                }
                KeyCode::Down => {
                    if !self.candidates.is_empty() {
                        self.selected_idx = (self.selected_idx + 1) % self.candidates.len();
                    }
                    None
                }
                KeyCode::Enter => {
                    if !self.candidates.is_empty() && self.selected_idx < self.candidates.len() {
                        let chosen = self.candidates[self.selected_idx].clone();
                        self.is_open = false;
                        Some(NicotineModalAction::SelectCandidate(chosen))
                    } else if !self.query_input.trim().is_empty() {
                        let q = self.query_input.trim().to_string();
                        Some(NicotineModalAction::SubmitSearch(q))
                    } else {
                        None
                    }
                }
                KeyCode::Char(c) => {
                    self.query_input.push(c);
                    None
                }
                KeyCode::Backspace => {
                    self.query_input.pop();
                    None
                }
                _ => None,
            },
        }
    }

    pub fn render(&mut self, frame: &mut Frame, area: Rect, palette: &ThemePalette) {
        if !self.is_open {
            return;
        }
        self.hitboxes = NicotineModalHitboxes::default();

        let popup_width = (area.width * 85 / 100).max(64).min(area.width);
        let popup_width = if self.view_mode == NicotineModalView::Sharing {
            area.width.min(112)
        } else {
            popup_width
        };
        let popup_height = (area.height * 80 / 100).max(18).min(area.height);
        let x = (area.width.saturating_sub(popup_width)) / 2;
        let y = (area.height.saturating_sub(popup_height)) / 2;
        let modal_area = Rect::new(x, y, popup_width, popup_height);
        self.hitboxes.modal_rect = modal_area;

        frame.render_widget(Clear, modal_area);

        let border_style = Style::default().fg(palette.accent);

        match self.view_mode {
            NicotineModalView::Sharing => {
                self.sharing.render(frame, modal_area, palette);
            }
            NicotineModalView::Accounts => {
                self.render_accounts_view(frame, modal_area, border_style, palette)
            }
            NicotineModalView::ManualEntry => {
                self.render_manual_entry_view(frame, modal_area, border_style, palette)
            }
            NicotineModalView::Candidates => {
                self.render_candidates_view(frame, modal_area, border_style, palette)
            }
        }
    }

    fn render_accounts_view(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        border_style: Style,
        palette: &ThemePalette,
    ) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(border_style)
            .title(Span::styled(
                " [ SOULSEEK / NICOTINE+ ACCOUNT DISCOVERY & MANAGER ] ",
                Style::default()
                    .fg(palette.primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_alignment(Alignment::Center);

        let inner = block.inner(area);
        frame.render_widget(block, area);

        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Status header + Sharing policy line
                Constraint::Min(6),    // Account list or empty guidance
                Constraint::Length(2), // Hotkey footer
            ])
            .split(inner);

        // Header status & connection health (engine-agnostic)
        let orch = SoulseekOrchestrator::global();
        let soulseek_online = orch.is_online();
        let share_policy = self.sharing.settings().policy;
        let daemon_badge = if self.is_connecting {
            let spin = CONNECT_SPINNER_FRAMES[self.spinner_idx % CONNECT_SPINNER_FRAMES.len()];
            Span::styled(
                format!(" [{} Connecting...] ", spin),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )
        } else if soulseek_online {
            Span::styled(
                " [● Soulseek Online] ",
                Style::default()
                    .fg(Color::Green)
                    .add_modifier(Modifier::BOLD),
            )
        } else {
            Span::styled(
                " [○ Soulseek Offline: Press Enter or M] ",
                Style::default()
                    .fg(Color::LightRed)
                    .add_modifier(Modifier::BOLD),
            )
        };

        let status_color = if self.connect_error.is_some() {
            Color::LightRed
        } else if self.is_connecting {
            Color::Cyan
        } else {
            Color::Yellow
        };

        let share_color = if share_policy.is_polite() {
            Color::Green
        } else {
            Color::DarkGray
        };

        let controls = if self.sharing.external() {
            " [H] Sharing  "
        } else {
            " [H] Sharing  [S] Polite / Off "
        };
        let buttons = Rect::new(layout[0].x, layout[0].y + 1, layout[0].width, 1);
        self.hitboxes.btn_details = Rect::new(buttons.x, buttons.y, 12.min(buttons.width), 1);
        let header_p = Paragraph::new(vec![
            Line::from(vec![
                daemon_badge,
                Span::styled(&self.status_msg, Style::default().fg(status_color)),
            ]),
            Line::from(vec![
                Span::styled(controls, Style::default().fg(palette.accent)),
                Span::styled(self.sharing.summary(), Style::default().fg(share_color)),
            ]),
            Line::from(Span::styled(
                self.sharing.status(),
                Style::default().fg(Color::Yellow),
            )),
        ]);
        frame.render_widget(header_p, layout[0]);
        self.sharing.account_toggle = Rect::new(
            buttons.x + 13,
            buttons.y,
            buttons.width.saturating_sub(13).min(17),
            1,
        );

        if self.accounts.is_empty() {
            let guidance = vec![
                Line::from(Span::styled("  No Soulseek accounts detected on this device.", Style::default().fg(Color::Red).add_modifier(Modifier::BOLD))),
                Line::from(""),
                Line::from(Span::styled("  To acquire authentic lossless FLAC files directly from the P2P swarm:", Style::default().fg(Color::White))),
                Line::from(Span::styled("  1. Download and log in to Nicotine+ (https://nicotine-plus.org) or SoulseekQt.", Style::default().fg(Color::Gray))),
                Line::from(Span::styled("  2. Or press [M] to enter your Soulseek username and password manually.", Style::default().fg(Color::Yellow))),
                Line::from(Span::styled("  3. Or press [R] to re-scan storage after logging into your client.", Style::default().fg(Color::Gray))),
                Line::from(""),
                Line::from(Span::styled("  (Orchestria automatically saves your active credentials to ~/.config/orchestria/soulseek.ini)", Style::default().fg(Color::DarkGray))),
            ];
            let guidance_p = Paragraph::new(guidance);
            frame.render_widget(guidance_p, layout[1]);

            let b_manual = " [M] Manual Entry ";
            let b_sharing = if self.sharing.external() {
                ""
            } else {
                " [S] Polite / Off "
            };
            let b_scan = " [R] Re-Scan Storage ";
            let b_close = " [Esc] Dismiss ";
            let sep = " | ";
            let fy = layout[2].y;
            let mut fx = layout[2].x;
            let sw = sep.chars().count() as u16;
            self.hitboxes.btn_manual = Rect::new(fx, fy, b_manual.chars().count() as u16, 1);
            fx += b_manual.chars().count() as u16 + sw;
            if !b_sharing.is_empty() {
                self.hitboxes.btn_sharing = Rect::new(fx, fy, b_sharing.chars().count() as u16, 1);
                fx += b_sharing.chars().count() as u16 + sw;
            }
            self.hitboxes.btn_scan = Rect::new(fx, fy, b_scan.chars().count() as u16, 1);
            fx += b_scan.chars().count() as u16 + sw;
            self.hitboxes.btn_close = Rect::new(fx, fy, b_close.chars().count() as u16, 1);

            let mut footer_spans = vec![Span::styled(
                b_manual,
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )];
            if !b_sharing.is_empty() {
                footer_spans.push(Span::raw(sep));
                footer_spans.push(Span::styled(
                    b_sharing,
                    Style::default()
                        .fg(Color::Yellow)
                        .add_modifier(Modifier::BOLD),
                ));
            }
            footer_spans.push(Span::raw(sep));
            footer_spans.push(Span::styled(b_scan, Style::default().fg(Color::Green)));
            footer_spans.push(Span::raw(sep));
            footer_spans.push(Span::styled(b_close, Style::default().fg(Color::DarkGray)));
            let footer = Line::from(footer_spans);
            frame.render_widget(Paragraph::new(footer), layout[2]);
        } else {
            let mut list_lines = Vec::new();
            list_lines.push(Line::from(vec![
                Span::styled(
                    " SEL ",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "USERNAME        ",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "SOURCE CLIENT / LOCATION                    ",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::styled(
                    "STATUS",
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
            ]));

            let live_online_user = if soulseek_online {
                orch.active_username()
            } else {
                None
            };

            for (idx, acc) in self.accounts.iter().enumerate() {
                let row_y = layout[1].y + 1 + idx as u16;
                if row_y < layout[1].y + layout[1].height {
                    self.hitboxes
                        .account_rows
                        .push((Rect::new(layout[1].x, row_y, layout[1].width, 1), idx));
                }
                let is_selected = idx == self.selected_account_idx;

                let marker = if is_selected { " [▸] " } else { " [ ] " };
                let user_col = format!("{:<16}", truncate_str(&acc.username, 16));
                let source_col = format!("{:<44}", truncate_str(&acc.source, 44));
                let is_live_this = live_online_user
                    .as_deref()
                    .map(|u| u.eq_ignore_ascii_case(&acc.username))
                    .unwrap_or(false);
                let status_col = if is_live_this {
                    Span::styled(
                        " [ONLINE • VERIFIED] ",
                        Style::default()
                            .fg(Color::Green)
                            .add_modifier(Modifier::BOLD),
                    )
                } else if acc.is_active {
                    Span::styled(" [Saved • Offline] ", Style::default().fg(Color::Yellow))
                } else {
                    Span::styled(" [Standby] ", Style::default().fg(Color::DarkGray))
                };

                let row_style = if is_selected {
                    Style::default()
                        .fg(palette.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(palette.text)
                };

                list_lines.push(Line::from(vec![
                    Span::styled(
                        marker,
                        Style::default()
                            .fg(palette.accent)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(user_col, row_style),
                    Span::styled(source_col, Style::default().fg(Color::Gray)),
                    status_col,
                ]));
            }

            let accounts_p = Paragraph::new(list_lines);
            frame.render_widget(accounts_p, layout[1]);

            let b_sign = " [Enter] Sign In ";
            let b_logout = " [L] Logout ";
            let b_remove = " [X] Remove ";
            let b_sharing = if self.sharing.external() {
                ""
            } else {
                " [S] Polite / Off "
            };
            let b_manual = " [M] Manual ";
            let b_scan = " [R] Scan ";
            let b_close = " [Esc] Close ";
            let sep = " | ";
            let sw = sep.chars().count() as u16;
            let max_x = layout[2].x.saturating_add(layout[2].width);

            // Split cleanly across 2 rows whenever the modal is narrower than all buttons on 1 row
            let mut active_btns = vec![b_sign, b_logout, b_remove];
            if !b_sharing.is_empty() {
                active_btns.push(b_sharing);
            }
            active_btns.extend([b_manual, b_scan, b_close]);
            let one_row_needed: u16 = active_btns
                .iter()
                .map(|s| s.chars().count() as u16)
                .sum::<u16>()
                + sw * (active_btns.len().saturating_sub(1) as u16);

            let place = |fx: &mut u16, fy: u16, lbl: &str| -> Rect {
                if lbl.is_empty() {
                    return Rect::default();
                }
                let w = lbl.chars().count() as u16;
                let clamped_w = w.min(max_x.saturating_sub(*fx));
                let r = if clamped_w > 0 {
                    Rect::new(*fx, fy, clamped_w, 1)
                } else {
                    Rect::default()
                };
                *fx = fx.saturating_add(w + sw);
                r
            };

            let footer_lines = if one_row_needed <= layout[2].width {
                let mut fx = layout[2].x;
                let fy = layout[2].y;
                self.hitboxes.btn_sign_in = place(&mut fx, fy, b_sign);
                self.hitboxes.btn_logout = place(&mut fx, fy, b_logout);
                self.hitboxes.btn_remove = place(&mut fx, fy, b_remove);
                self.hitboxes.btn_sharing = place(&mut fx, fy, b_sharing);
                self.hitboxes.btn_manual = place(&mut fx, fy, b_manual);
                self.hitboxes.btn_scan = place(&mut fx, fy, b_scan);
                self.hitboxes.btn_close = place(&mut fx, fy, b_close);
                let mut spans = vec![
                    Span::styled(
                        b_sign,
                        Style::default()
                            .fg(Color::Cyan)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(sep),
                    Span::styled(
                        b_logout,
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::raw(sep),
                    Span::styled(
                        b_remove,
                        Style::default()
                            .fg(Color::LightRed)
                            .add_modifier(Modifier::BOLD),
                    ),
                ];
                if !b_sharing.is_empty() {
                    spans.push(Span::raw(sep));
                    spans.push(Span::styled(b_sharing, Style::default().fg(Color::Green)));
                }
                spans.extend([
                    Span::raw(sep),
                    Span::styled(b_manual, Style::default().fg(Color::Magenta)),
                    Span::raw(sep),
                    Span::styled(b_scan, Style::default().fg(Color::White)),
                    Span::raw(sep),
                    Span::styled(b_close, Style::default().fg(Color::DarkGray)),
                ]);
                vec![Line::from(spans)]
            } else {
                let mut fx1 = layout[2].x;
                let fy1 = layout[2].y;
                self.hitboxes.btn_sign_in = place(&mut fx1, fy1, b_sign);
                self.hitboxes.btn_logout = place(&mut fx1, fy1, b_logout);
                self.hitboxes.btn_remove = place(&mut fx1, fy1, b_remove);

                let mut fx2 = layout[2].x;
                let fy2 = layout[2].y.saturating_add(1);
                self.hitboxes.btn_sharing = place(&mut fx2, fy2, b_sharing);
                self.hitboxes.btn_manual = place(&mut fx2, fy2, b_manual);
                self.hitboxes.btn_scan = place(&mut fx2, fy2, b_scan);
                self.hitboxes.btn_close = place(&mut fx2, fy2, b_close);

                let mut row2 = Vec::new();
                if !b_sharing.is_empty() {
                    row2.push(Span::styled(b_sharing, Style::default().fg(Color::Green)));
                    row2.push(Span::raw(sep));
                }
                row2.extend([
                    Span::styled(b_manual, Style::default().fg(Color::Magenta)),
                    Span::raw(sep),
                    Span::styled(b_scan, Style::default().fg(Color::White)),
                    Span::raw(sep),
                    Span::styled(b_close, Style::default().fg(Color::DarkGray)),
                ]);
                vec![
                    Line::from(vec![
                        Span::styled(
                            b_sign,
                            Style::default()
                                .fg(Color::Cyan)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(sep),
                        Span::styled(
                            b_logout,
                            Style::default()
                                .fg(Color::Yellow)
                                .add_modifier(Modifier::BOLD),
                        ),
                        Span::raw(sep),
                        Span::styled(
                            b_remove,
                            Style::default()
                                .fg(Color::LightRed)
                                .add_modifier(Modifier::BOLD),
                        ),
                    ]),
                    Line::from(row2),
                ]
            };
            frame.render_widget(Paragraph::new(footer_lines), layout[2]);
        }
    }

    fn render_manual_entry_view(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        border_style: Style,
        palette: &ThemePalette,
    ) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(border_style)
            .title(Span::styled(
                " [ MANUAL SOULSEEK ACCOUNT SETUP ] ",
                Style::default()
                    .fg(palette.primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_alignment(Alignment::Center);

        let inner = block.inner(area);
        frame.render_widget(block, area);

        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(2), // Guidance
                Constraint::Length(3), // Username field
                Constraint::Length(3), // Password field
                Constraint::Min(2),    // Note
                Constraint::Length(2), // Controls
            ])
            .split(inner);

        let guide_p = Paragraph::new(Span::styled(
            " Enter your Soulseek username and password below (free registration via Nicotine+/SoulseekQt):",
            Style::default().fg(Color::White),
        ));
        frame.render_widget(guide_p, layout[0]);

        // Username
        self.hitboxes.manual_user_rect = layout[1];
        let user_border = if self.manual_field == 0 {
            Color::Yellow
        } else {
            Color::DarkGray
        };
        let user_p = Paragraph::new(self.manual_username.as_str()).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(user_border))
                .title(" Username "),
        );
        frame.render_widget(user_p, layout[1]);

        // Password (masked)
        self.hitboxes.manual_pass_rect = layout[2];
        let pass_border = if self.manual_field == 1 {
            Color::Yellow
        } else {
            Color::DarkGray
        };
        let masked_pass: String = "•".repeat(self.manual_password.len());
        let pass_p = Paragraph::new(masked_pass.as_str()).block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(Style::default().fg(pass_border))
                .title(" Password "),
        );
        frame.render_widget(pass_p, layout[2]);

        let mut note_lines = vec![Line::from("")];
        if self.is_connecting {
            let spin = CONNECT_SPINNER_FRAMES[self.spinner_idx % CONNECT_SPINNER_FRAMES.len()];
            note_lines.push(Line::from(Span::styled(
                format!(" [{}] {}", spin, self.status_msg),
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )));
            note_lines.push(Line::from(""));
        } else if let Some(ref err) = self.connect_error {
            note_lines.push(Line::from(Span::styled(
                format!(" [!] {}", err),
                Style::default()
                    .fg(Color::LightRed)
                    .add_modifier(Modifier::BOLD),
            )));
            note_lines.push(Line::from(""));
        }
        note_lines.push(Line::from(Span::styled(
            " • Just enter your Soulseek username & password — zero configuration required",
            Style::default().fg(Color::DarkGray),
        )));
        note_lines.push(Line::from(Span::styled(
            " • Instant built-in Soulseek engine with automatic seamless fallback",
            Style::default().fg(Color::DarkGray),
        )));
        note_lines.push(Line::from(Span::styled(
            " • Live authentication verifies your account directly against server.slsknet.org",
            Style::default().fg(Color::DarkGray),
        )));
        let note_p = Paragraph::new(note_lines);
        frame.render_widget(note_p, layout[3]);

        let footer = if self.is_connecting {
            let b_conn = " Connecting & verifying with Soulseek... ";
            let b_cancel = " [Esc] Cancel ";
            let sep = " | ";
            self.hitboxes.manual_back_btn = Rect::new(
                layout[4].x + (b_conn.chars().count() + sep.chars().count()) as u16,
                layout[4].y,
                b_cancel.chars().count() as u16,
                1,
            );
            Line::from(vec![
                Span::styled(
                    b_conn,
                    Style::default()
                        .fg(Color::Cyan)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(sep),
                Span::styled(b_cancel, Style::default().fg(Color::DarkGray)),
            ])
        } else {
            let b_tab = " [Tab / ↑↓] Switch Field ";
            let b_sub = " [Enter] Sign In & Verify ";
            let b_back = " [Esc] Back to Accounts ";
            let sep = " | ";
            let sw = sep.chars().count() as u16;
            let mut fx = layout[4].x + b_tab.chars().count() as u16 + sw;
            self.hitboxes.manual_submit_btn =
                Rect::new(fx, layout[4].y, b_sub.chars().count() as u16, 1);
            fx += b_sub.chars().count() as u16 + sw;
            self.hitboxes.manual_back_btn =
                Rect::new(fx, layout[4].y, b_back.chars().count() as u16, 1);
            Line::from(vec![
                Span::styled(b_tab, Style::default().fg(Color::Cyan)),
                Span::raw(sep),
                Span::styled(
                    b_sub,
                    Style::default()
                        .fg(Color::Green)
                        .add_modifier(Modifier::BOLD),
                ),
                Span::raw(sep),
                Span::styled(b_back, Style::default().fg(Color::DarkGray)),
            ])
        };
        frame.render_widget(Paragraph::new(footer), layout[4]);
    }

    fn render_candidates_view(
        &mut self,
        frame: &mut Frame,
        area: Rect,
        border_style: Style,
        palette: &ThemePalette,
    ) {
        let block = Block::default()
            .borders(Borders::ALL)
            .border_style(border_style)
            .title(Span::styled(
                " [ NICOTINE+ LOSSLESS P2P RETRIEVAL ] ",
                Style::default()
                    .fg(palette.primary)
                    .add_modifier(Modifier::BOLD),
            ))
            .title_alignment(Alignment::Center);

        let inner = block.inner(area);
        frame.render_widget(block, area);

        let layout = Layout::default()
            .direction(Direction::Vertical)
            .constraints([
                Constraint::Length(3), // Account info & search input
                Constraint::Min(6),    // Candidates table
                Constraint::Length(2), // Status bar & hotkeys
            ])
            .split(inner);

        let user_str = self
            .config
            .as_ref()
            .map(|c| format!("User: {}", c.username))
            .unwrap_or_else(|| "Local account".to_string());

        let input_line = Line::from(vec![
            Span::styled(
                format!(" [{}] Search: ", user_str),
                Style::default()
                    .fg(Color::Yellow)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                if self.query_input.is_empty() {
                    "Type query and press Enter..."
                } else {
                    &self.query_input
                },
                Style::default().fg(Color::White),
            ),
        ]);

        let input_p = Paragraph::new(input_line).block(
            Block::default()
                .borders(Borders::BOTTOM)
                .border_style(Style::default().fg(Color::DarkGray)),
        );
        frame.render_widget(input_p, layout[0]);

        let mut list_lines = Vec::new();
        list_lines.push(Line::from(vec![
            Span::styled(
                " RANK ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "PEER        ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "FORMAT  ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "DEPTH   ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "BITRATE  ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "SIZE     ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "SPEED     ",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
            Span::styled(
                "FILENAME",
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            ),
        ]));

        if self.candidates.is_empty() {
            list_lines.push(Line::from(Span::styled(
                "  No candidates loaded. Press Enter to search Nicotine+ network.",
                Style::default().fg(Color::DarkGray),
            )));
        } else {
            for (idx, c) in self.candidates.iter().take(15).enumerate() {
                let row_y = layout[1].y + 1 + idx as u16;
                if row_y < layout[1].y + layout[1].height {
                    self.hitboxes
                        .candidate_rows
                        .push((Rect::new(layout[1].x, row_y, layout[1].width, 1), idx));
                }
                let is_selected = idx == self.selected_idx;

                let rank_str = if is_selected {
                    format!(" ▸#{:02} ", idx + 1)
                } else {
                    format!("  #{:02} ", idx + 1)
                };
                let peer_str = format!("{:<12}", truncate_str(&c.username, 12));
                let fmt_str = if c.is_flac() {
                    "FLAC    "
                } else if c.is_wav() {
                    "WAV     "
                } else {
                    "MP3     "
                };
                let depth_str = c
                    .bit_depth
                    .map(|d| format!("{:02}-bit  ", d))
                    .unwrap_or_else(|| "--      ".into());
                let br_str = c
                    .bitrate_kbps
                    .map(|b| format!("{:>4}kbps ", b))
                    .unwrap_or_else(|| "--       ".into());
                let size_str = format!("{:<9}", c.formatted_size());
                let speed_str = c
                    .speed_kbps
                    .map(|s| format!("{:.0}KB/s   ", s))
                    .unwrap_or_else(|| "--        ".into());
                let name_str = truncate_str(&c.filename, 35);

                let row_style = if is_selected {
                    Style::default()
                        .fg(palette.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(palette.text)
                };

                list_lines.push(Line::from(vec![
                    Span::styled(rank_str, Style::default().fg(Color::Green)),
                    Span::styled(peer_str, row_style),
                    Span::styled(fmt_str, Style::default().fg(Color::Magenta)),
                    Span::styled(depth_str, Style::default().fg(Color::Cyan)),
                    Span::styled(br_str, Style::default().fg(Color::White)),
                    Span::styled(size_str, Style::default().fg(Color::DarkGray)),
                    Span::styled(speed_str, Style::default().fg(Color::LightBlue)),
                    Span::styled(name_str, row_style),
                ]));
            }
        }

        let candidates_p = Paragraph::new(list_lines);
        frame.render_widget(candidates_p, layout[1]);

        let status_line = Line::from(vec![
            Span::styled(&self.status_msg, Style::default().fg(Color::Yellow)),
            Span::raw(" | "),
            Span::styled(
                "[A] Accounts  [Enter] Select / Search  [Up/Down] Navigate  [Esc] Close",
                Style::default().fg(Color::DarkGray),
            ),
        ]);
        let status_p = Paragraph::new(status_line);
        frame.render_widget(status_p, layout[2]);
    }
}

fn truncate_str(s: &str, max_len: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() > max_len {
        let prefix: String = chars.into_iter().take(max_len.saturating_sub(3)).collect();
        format!("{}...", prefix)
    } else {
        s.to_string()
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn soulseek_sharing_mouse_and_keys_work_after_resize() {
        use ratatui::{backend::TestBackend, Terminal};
        let mut modal = NicotineModal::new();
        modal.open_accounts();
        let mut terminal = Terminal::new(TestBackend::new(100, 25)).unwrap();
        let theme = ThemePalette::default();
        terminal
            .draw(|frame| modal.render(frame, frame.area(), &theme))
            .unwrap();
        let details = modal.hitboxes.btn_details;
        modal.handle_click(details.x, details.y, false);
        assert_eq!(modal.view_mode, NicotineModalView::Sharing);
        for width in [100, 50, 32] {
            terminal.backend_mut().resize(width, 20);
            terminal
                .draw(|frame| modal.render(frame, frame.area(), &theme))
                .unwrap();
            let area = modal.hitboxes.modal_rect;
            assert_eq!(
                modal.sharing.click(area.x + 2, area.y + 1),
                Some(KeyCode::Esc)
            );
        }
        modal.handle_key(KeyCode::Esc);
        assert_eq!(modal.view_mode, NicotineModalView::Accounts);
        modal.handle_key(KeyCode::Char('h'));
        assert_eq!(modal.view_mode, NicotineModalView::Sharing);
    }

    #[test]
    pub fn test_nicotine_modal_creation_and_rescan() {
        let mut modal = NicotineModal::new();
        assert_eq!(modal.view_mode, NicotineModalView::Accounts);
        assert!(!modal.is_open);

        modal.open_accounts();
        assert!(modal.is_open);
        assert_eq!(modal.view_mode, NicotineModalView::Accounts);
    }

    #[test]
    pub fn test_nicotine_modal_daemon_restart_action() {
        let mut modal = NicotineModal::new();
        modal.open_accounts();

        let action_d = modal.handle_key(KeyCode::Char('d'));
        assert_eq!(action_d, Some(NicotineModalAction::RestartDaemon));

        let action_f5 = modal.handle_key(KeyCode::F(5));
        assert_eq!(action_f5, Some(NicotineModalAction::RestartDaemon));
    }

    #[test]
    pub fn test_nicotine_modal_logout_and_remove_keys() {
        let mut modal = NicotineModal::new();
        modal.open_accounts();
        modal.accounts = vec![DiscoveredAccount {
            username: "audiophile".into(),
            password: Some("pass".into()),
            source: "Orchestria Config".into(),
            config_path: None,
            is_active: true,
        }];
        modal.selected_account_idx = 0;

        assert_eq!(
            modal.handle_key(KeyCode::Char('l')),
            Some(NicotineModalAction::Logout)
        );
        assert_eq!(
            modal.handle_key(KeyCode::Char('x')),
            Some(NicotineModalAction::RemoveAccount(
                modal.accounts[0].clone()
            ))
        );
        assert_eq!(
            modal.handle_key(KeyCode::Delete),
            Some(NicotineModalAction::RemoveAccount(
                modal.accounts[0].clone()
            ))
        );
    }
}
