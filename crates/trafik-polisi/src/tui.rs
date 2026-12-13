//! `izle` TUI'si (trafikci'den taşındı). Seçili sürece `l` ile limit konur.

use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

use anyhow::Result;
use ratatui::{
    DefaultTerminal, Frame,
    crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Clear, Paragraph, Row, Sparkline, Table, TableState, Wrap},
};
use tp_cekirdek::{
    hiz,
    model::{HISTORY_LEN, Process, Sort, Tracker, visible},
    motor::Hedef,
};
use tp_ortak::sayac::ProcessKey;

use crate::{Monitor, Snapshot, schedule_next};

/// Tuş işleme sonucu: TUI'nin dışarıya yaptırmak istediği iş.
#[derive(Debug, PartialEq, Eq)]
pub enum Eylem {
    Devam,
    Cik,
    LimitKoy { hedef: Hedef, hiz: u64 },
    LimitKaldir { hedef: Hedef },
}

#[derive(Default)]
struct View {
    selection: Option<ProcessKey>,
    table: TableState,
    filter: String,
    editing: bool,
    help: bool,
    sort: Sort,
    indices: Vec<usize>,
    /// Limit girişi: (hedef, yalnızca bu PID mi?, yazılan metin)
    limit_girisi: Option<(Hedef, String)>,
    durum_mesaji: Option<(Instant, String, bool)>,
}

impl View {
    fn refresh(&mut self, rows: &[Process]) {
        self.indices = visible(rows, &self.filter, self.sort);
        let selected = self
            .selection
            .and_then(|key| {
                self.indices
                    .iter()
                    .position(|&index| rows[index].key == key)
            })
            .or_else(|| self.table.selected())
            .unwrap_or(0)
            .min(self.indices.len().saturating_sub(1));
        self.select(rows, selected);
    }

    fn select(&mut self, rows: &[Process], index: usize) {
        self.selection = self.indices.get(index).map(|&i| rows[i].key);
        self.table.select(self.selection.map(|_| index));
    }

    fn secili<'a>(&self, rows: &'a [Process]) -> Option<&'a Process> {
        self.table
            .selected()
            .and_then(|i| self.indices.get(i))
            .and_then(|&i| rows.get(i))
    }

    fn mesaj(&mut self, metin: String, hata: bool) {
        self.durum_mesaji = Some((Instant::now(), metin, hata));
    }

    fn key(&mut self, key: KeyEvent, rows: &[Process]) -> Eylem {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            return Eylem::Cik;
        }
        if let Some((hedef, metin)) = &mut self.limit_girisi {
            match key.code {
                KeyCode::Esc => self.limit_girisi = None,
                KeyCode::Backspace => {
                    metin.pop();
                }
                KeyCode::Char(c) if !c.is_control() => metin.push(c),
                KeyCode::Enter => {
                    let hedef = hedef.clone();
                    let metin = std::mem::take(metin);
                    if metin.trim().is_empty() {
                        self.limit_girisi = None;
                        return Eylem::LimitKaldir { hedef };
                    }
                    match hiz::ayristir(&metin) {
                        Ok(hiz) => {
                            self.limit_girisi = None;
                            return Eylem::LimitKoy { hedef, hiz };
                        }
                        Err(e) => {
                            // Girişi açık bırak: kullanıcı düzeltebilsin.
                            self.limit_girisi = Some((hedef, metin));
                            self.mesaj(e.to_string(), true);
                        }
                    }
                }
                _ => {}
            }
            return Eylem::Devam;
        }
        if self.help {
            match key.code {
                KeyCode::Char('q') => return Eylem::Cik,
                KeyCode::Esc | KeyCode::Char('?') | KeyCode::F(1) => self.help = false,
                _ => {}
            }
            return Eylem::Devam;
        }
        if self.editing {
            match key.code {
                KeyCode::Esc => {
                    self.filter.clear();
                    self.editing = false;
                }
                KeyCode::Enter => self.editing = false,
                KeyCode::Backspace => {
                    self.filter.pop();
                }
                KeyCode::Char(c) if !c.is_control() => self.filter.push(c),
                _ => {}
            }
            self.refresh(rows);
            return Eylem::Devam;
        }

        let current = self.table.selected().unwrap_or(0);
        let last = self.indices.len().saturating_sub(1);
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => return Eylem::Cik,
            KeyCode::Char('?') | KeyCode::F(1) => self.help = true,
            KeyCode::Char('/') => self.editing = true,
            KeyCode::Char('s') => {
                self.sort = self.sort.next();
                self.refresh(rows);
            }
            KeyCode::Up | KeyCode::Char('k') => self.select(rows, current.saturating_sub(1)),
            KeyCode::Down | KeyCode::Char('j') => self.select(rows, (current + 1).min(last)),
            KeyCode::Home => self.select(rows, 0),
            KeyCode::End => self.select(rows, last),
            // l: süreç adına göre (aynı adlı tüm süreçler), L: yalnızca bu PID
            KeyCode::Char('l') => {
                if let Some(p) = self.secili(rows) {
                    self.limit_girisi = Some((Hedef::Comm(p.comm.clone()), String::new()));
                }
            }
            KeyCode::Char('L') => {
                if let Some(p) = self.secili(rows) {
                    self.limit_girisi = Some((Hedef::Pid(p.key.pid), String::new()));
                }
            }
            KeyCode::Char('x') => {
                if let Some(p) = self.secili(rows) {
                    return Eylem::LimitKaldir {
                        hedef: Hedef::Comm(p.comm.clone()),
                    };
                }
            }
            _ => {}
        }
        Eylem::Devam
    }
}

pub fn run(monitor: &mut Monitor, interval: Duration, stopped: &AtomicBool) -> Result<()> {
    let mut terminal = match ratatui::try_init() {
        Ok(terminal) => terminal,
        Err(error) => {
            let _ = ratatui::try_restore();
            return Err(error.into());
        }
    };
    let result = event_loop(&mut terminal, monitor, interval, stopped);
    let restored = ratatui::try_restore();
    result?;
    restored?;
    Ok(())
}

fn event_loop(
    terminal: &mut DefaultTerminal,
    monitor: &mut Monitor,
    interval: Duration,
    stopped: &AtomicBool,
) -> Result<()> {
    let mut view = View::default();
    let mut snapshot = Snapshot {
        source: monitor.source.name(),
        elapsed_ms: 0,
        interval_ms: 0,
        processes: Vec::new(),
    };
    let mut next = Instant::now() + interval;
    let mut dirty = true;

    while !stopped.load(Ordering::Relaxed) {
        if Instant::now() >= next {
            snapshot = monitor.sample()?;
            view.refresh(&snapshot.processes);
            next = schedule_next(next, interval);
            dirty = true;
        }
        if view
            .durum_mesaji
            .as_ref()
            .is_some_and(|(t, _, _)| t.elapsed() > Duration::from_secs(5))
        {
            view.durum_mesaji = None;
            dirty = true;
        }
        if dirty {
            terminal.draw(|frame| draw(frame, &mut view, &snapshot, &monitor.tracker))?;
            dirty = false;
        }

        let delay = next
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(100));
        if event::poll(delay)? {
            match event::read()? {
                Event::Key(key)
                    if matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) =>
                {
                    match view.key(key, &snapshot.processes) {
                        Eylem::Cik => break,
                        Eylem::Devam => {}
                        Eylem::LimitKoy { hedef, hiz } => {
                            let r = monitor.arkauc.limit_koy(hedef, hiz);
                            view.mesaj(sonuc_metni(&r), r.is_err());
                            next = Instant::now(); // limit sütununu hemen tazele
                        }
                        Eylem::LimitKaldir { hedef } => {
                            let r = monitor.arkauc.limit_kaldir(hedef);
                            view.mesaj(sonuc_metni(&r), r.is_err());
                            next = Instant::now();
                        }
                    }
                    dirty = true;
                }
                Event::Resize(_, _) => dirty = true,
                _ => {}
            }
        }
    }
    Ok(())
}

fn sonuc_metni(r: &Result<String>) -> String {
    match r {
        Ok(m) => m.clone(),
        Err(e) => format!("{e:#}"),
    }
}

fn draw(frame: &mut Frame<'_>, view: &mut View, snapshot: &Snapshot, tracker: &Tracker) {
    let area = frame.area();
    let charts = if area.height >= 16 { 8 } else { 0 };
    let [title, list, detail, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(2),
        Constraint::Length(charts),
        Constraint::Length(1),
    ])
    .areas(area);
    let source = if snapshot.source == "demo" {
        "Demo"
    } else {
        "Canlı"
    };
    frame.render_widget(
        Paragraph::new(format!("trafik-polisi · {source} · {}", view.sort.label()))
            .style(Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)),
        title,
    );

    let wide = area.width >= 80;
    let widths = [
        Constraint::Length(8),
        Constraint::Min(10),
        Constraint::Length(13),
        Constraint::Length(13),
        Constraint::Length(13),
        Constraint::Length(13),
    ];
    let columns = if wide { 6 } else { 5 };
    let header = Row::new(
        ["PID", "Süreç", "İndirme", "Yükleme", "Toplam", "Limit"][..columns]
            .iter()
            .copied(),
    )
    .style(Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD));

    let rows = view.indices.iter().map(|&index| {
        let row = &snapshot.processes[index];
        let limit = row
            .limit_bayt_sn
            .map_or_else(|| "—".to_string(), hiz::bicimle);
        let cells = [
            row.key.pid.to_string(),
            row.comm.clone(),
            format!("{}/s", format_bytes(row.rx_bytes_per_sec.into())),
            format!("{}/s", format_bytes(row.tx_bytes_per_sec.into())),
            format_bytes(u128::from(row.rx_bytes) + u128::from(row.tx_bytes)),
            limit,
        ];
        let satir = Row::new(cells.into_iter().take(columns));
        if row.limit_bayt_sn.is_some() {
            satir.style(Style::new().fg(Color::Yellow))
        } else {
            satir
        }
    });
    let table = Table::new(rows, &widths[..columns])
        .header(header)
        .column_spacing(1)
        .row_highlight_style(Style::new().fg(Color::Black).bg(Color::Cyan))
        .highlight_symbol("▸ ")
        .block(Block::bordered().title(format!(
            " Süreçler · {}/{} ",
            view.indices.len(),
            snapshot.processes.len()
        )));
    frame.render_stateful_widget(table, list, &mut view.table);
    if view.indices.is_empty() && list.width > 4 && list.height > 3 {
        let message = if snapshot.processes.is_empty() {
            "Trafik bekleniyor"
        } else {
            "Filtreyle eşleşen süreç yok"
        };
        frame.render_widget(
            Paragraph::new(message),
            Rect::new(list.x + 2, list.y + 2, list.width - 4, 1),
        );
    }

    if charts > 0 {
        render_detail(frame, detail, view, snapshot, tracker);
    }
    let (status, stil) = if let Some((hedef, metin)) = &view.limit_girisi {
        (
            format!(
                "Limit [{hedef}] ▸ {metin}▏  (örn. 2mbit, 500KB/s · boş+Enter = kaldır · Esc iptal)"
            ),
            Style::new().fg(Color::Yellow),
        )
    } else if let Some((_, m, hata)) = &view.durum_mesaji {
        (
            m.clone(),
            Style::new().fg(if *hata { Color::Red } else { Color::Green }),
        )
    } else if view.editing {
        (
            format!("/{}▏  Enter uygula · Esc temizle", view.filter),
            Style::new().fg(Color::Gray),
        )
    } else if !view.filter.is_empty() {
        (
            format!(
                "/{}  ·  l limit  ·  s sırala  ·  ? yardım  ·  q çık",
                view.filter
            ),
            Style::new().fg(Color::Gray),
        )
    } else {
        (
            "↑↓ seç · l limit · x kaldır · / filtrele · s sırala · ? yardım · q çık".into(),
            Style::new().fg(Color::Gray),
        )
    };
    frame.render_widget(Paragraph::new(status).style(stil), footer);
    if view.help {
        render_help(frame, area);
    }
}

fn render_detail(
    frame: &mut Frame<'_>,
    detail: Rect,
    view: &View,
    snapshot: &Snapshot,
    tracker: &Tracker,
) {
    let Some(row) = view.secili(&snapshot.processes) else {
        return;
    };
    let limit = row.limit_bayt_sn.map_or_else(String::new, |rate| {
        format!(" · limit {}", hiz::bicimle(rate))
    });
    let title = format!(
        " {} · PID {} · cgroup {}{} ",
        row.comm, row.key.pid, row.key.cgroup_id, limit
    );
    let panel = Block::bordered().title(title);
    let [rx, tx] =
        Layout::vertical([Constraint::Length(3), Constraint::Length(3)]).areas(panel.inner(detail));
    frame.render_widget(panel, detail);
    let Some(history) = tracker.history(row.key) else {
        return;
    };
    let window = history.iter().skip(
        history
            .len()
            .saturating_sub(rx.width.saturating_sub(2) as usize),
    );
    let down: Vec<_> = window.clone().map(|sample| sample.rx).collect();
    let up: Vec<_> = window.map(|sample| sample.tx).collect();
    for (area, title, color, data) in [
        (rx, "İndirme", Color::Cyan, down),
        (tx, "Yükleme", Color::Yellow, up),
    ] {
        let max = data.iter().copied().max().unwrap_or(0).max(1);
        let text = format!(" {title} · {}/s tepe ", format_bytes(max.into()));
        let graph = Sparkline::default()
            .data(data)
            .max(max)
            .style(Style::new().fg(color))
            .block(Block::bordered().title(text));
        frame.render_widget(graph, area);
    }
}

fn render_help(frame: &mut Frame<'_>, area: Rect) {
    let width = area.width.min(64);
    let height = area.height.min(15);
    let popup = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, popup);
    let text = vec![
        Line::from("↑/↓ veya j/k  Süreç seç"),
        Line::from("Home/End     İlk/son süreç"),
        Line::from("l            Seçili sürecin ADIYLA eşleşen tüm süreçlere egress limiti koy"),
        Line::from("L            Yalnızca seçili PID'e limit koy"),
        Line::from("x            Seçili sürecin adı için manuel limiti kaldır"),
        Line::from("/            PID veya süreç adıyla filtrele"),
        Line::from("s            İndirme, yükleme ve toplama göre sırala"),
        Line::from("?/F1/Esc     Yardımı kapat"),
        Line::from("q/Ctrl+C     Çık"),
        Line::from(""),
        Line::from("Limit için `sudo trafik-polisi calistir` çalışıyor olmalı."),
        Line::from(format!("Grafikler son {HISTORY_LEN} örneği tutar.")),
    ];
    frame.render_widget(
        Paragraph::new(text)
            .block(Block::bordered().title(" Yardım "))
            .wrap(Wrap { trim: false }),
        popup,
    );
}

pub fn format_bytes(bytes: u128) -> String {
    for (unit, divisor) in [
        ("TiB", 1u128 << 40),
        ("GiB", 1 << 30),
        ("MiB", 1 << 20),
        ("KiB", 1 << 10),
    ] {
        if bytes >= divisor {
            let (whole, remainder) = (bytes / divisor, bytes % divisor);
            return format!("{whole}.{} {unit}", remainder * 10 / divisor);
        }
    }
    format!("{bytes} B")
}

/// Süreç tablosu için pid -> comm eşlemesi.
pub fn adlar(rows: &[Process]) -> HashMap<u32, String> {
    rows.iter().map(|r| (r.key.pid, r.comm.clone())).collect()
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend};

    use super::*;
    use crate::limitler::Arkauc;

    fn tus(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    fn demo_monitor() -> Monitor {
        Monitor::new(
            crate::kaynak::Source::Demo,
            Arkauc::yeni(true, std::path::PathBuf::new()),
        )
        .unwrap()
    }

    #[test]
    fn filtering_and_help_render_on_the_normal_draw_path() {
        let mut monitor = demo_monitor();
        let snapshot = monitor.sample().unwrap();
        let mut view = View::default();
        view.refresh(&snapshot.processes);
        for key in [KeyCode::Char('/'), KeyCode::Char('d'), KeyCode::Enter] {
            assert_eq!(view.key(tus(key), &snapshot.processes), Eylem::Devam);
        }
        assert_eq!(view.indices.len(), 1);
        assert_eq!(view.selection.unwrap().pid, 5811);

        let mut terminal = Terminal::new(TestBackend::new(100, 25)).unwrap();
        let render = |terminal: &mut Terminal<TestBackend>, view: &mut View| {
            terminal
                .draw(|frame| draw(frame, view, &snapshot, &monitor.tracker))
                .unwrap();
        };
        render(&mut terminal, &mut view);
        let buffer = terminal.backend().buffer().clone();
        assert!(format!("{buffer:?}").contains("Discord"));
        assert!(format!("{buffer:?}").contains("tepe"));

        view.key(tus(KeyCode::F(1)), &snapshot.processes);
        render(&mut terminal, &mut view);
        assert!(format!("{:?}", terminal.backend().buffer()).contains("Yardım"));
    }

    #[test]
    fn l_tusu_limit_girisini_acar_ve_eylem_uretir() {
        let mut monitor = demo_monitor();
        let snapshot = monitor.sample().unwrap();
        let mut view = View::default();
        view.refresh(&snapshot.processes);
        view.filter = "steam".into();
        view.refresh(&snapshot.processes);
        assert_eq!(
            view.key(tus(KeyCode::Char('l')), &snapshot.processes),
            Eylem::Devam
        );
        assert!(view.limit_girisi.is_some());
        for c in "2mbit".chars() {
            view.key(tus(KeyCode::Char(c)), &snapshot.processes);
        }
        let e = view.key(tus(KeyCode::Enter), &snapshot.processes);
        assert_eq!(
            e,
            Eylem::LimitKoy {
                hedef: Hedef::Comm("steam".into()),
                hiz: 250_000
            }
        );
        assert!(view.limit_girisi.is_none());
    }

    #[test]
    fn gecersiz_hiz_girisi_acik_kalir_ve_bos_giris_kaldirir() {
        let mut monitor = demo_monitor();
        let snapshot = monitor.sample().unwrap();
        let mut view = View::default();
        view.refresh(&snapshot.processes);
        view.key(tus(KeyCode::Char('L')), &snapshot.processes);
        for c in "abc".chars() {
            view.key(tus(KeyCode::Char(c)), &snapshot.processes);
        }
        assert_eq!(
            view.key(tus(KeyCode::Enter), &snapshot.processes),
            Eylem::Devam
        );
        assert!(view.limit_girisi.is_some(), "hatalı giriş düzeltilebilmeli");
        assert!(view.durum_mesaji.as_ref().is_some_and(|m| m.2));
        for _ in 0..3 {
            view.key(tus(KeyCode::Backspace), &snapshot.processes);
        }
        let e = view.key(tus(KeyCode::Enter), &snapshot.processes);
        assert!(matches!(
            e,
            Eylem::LimitKaldir {
                hedef: Hedef::Pid(_)
            }
        ));
        assert_eq!(
            view.key(tus(KeyCode::Char('q')), &snapshot.processes),
            Eylem::Cik
        );
    }

    #[test]
    fn demo_limiti_satirda_gorunur() {
        let mut monitor = demo_monitor();
        monitor
            .arkauc
            .limit_koy(Hedef::Comm("steam".into()), 250_000)
            .unwrap();
        let snapshot = monitor.sample().unwrap();
        let steam = snapshot
            .processes
            .iter()
            .find(|p| p.comm == "steam")
            .unwrap();
        assert_eq!(steam.limit_bayt_sn, Some(250_000));
        let firefox = snapshot
            .processes
            .iter()
            .find(|p| p.comm == "Firefox")
            .unwrap();
        assert_eq!(firefox.limit_bayt_sn, None);
    }
}
