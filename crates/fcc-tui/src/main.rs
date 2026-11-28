use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use fcc_core::{Members, Mode};
use fcc_node::cluster::{Cluster, Programs};
use fcc_node::telemetry::{PlantTelemetry, ReplicaTelemetry, Telemetry};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::symbols::Marker;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Axis, Block, Cell, Chart, Dataset, GraphType, Paragraph, Row, Table};
use ratatui::Frame;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const HISTORY: f64 = 20.0;
const LOG_LINES: usize = 6;

struct App {
    cluster: Cluster,
    selected: u8,
    replicas: Vec<Option<(ReplicaTelemetry, Instant)>>,
    partitioned: Vec<bool>,
    plant: Option<PlantTelemetry>,
    history: VecDeque<PlantTelemetry>,
    log: VecDeque<String>,
    flips: u32,
}

impl App {
    fn note(&mut self, text: String) {
        let t = self.plant.as_ref().map_or(0.0, |p| p.t);
        self.log.push_back(format!("{t:7.2} s  {text}"));
        while self.log.len() > LOG_LINES {
            self.log.pop_front();
        }
    }

    fn absorb(&mut self, telemetry: Telemetry) {
        match telemetry {
            Telemetry::Replica(r) => {
                let id = r.id as usize;
                if let Some((was, scrubs)) = self.replicas[id].as_ref().map(|(old, _)| (old.mode, old.scrubs)) {
                    if was != r.mode {
                        self.note(format!("replica {} is now {}", r.id, mode_name(r.mode)));
                    }
                    if r.scrubs > scrubs && r.mode == Mode::Active && was == Mode::Active {
                        self.note(format!("replica {} scrubbed its state from the majority", r.id));
                    }
                }
                self.replicas[id] = Some((r, Instant::now()));
            }
            Telemetry::Plant(p) => {
                if let Some(old) = self.plant.clone() {
                    if old.members != p.members {
                        self.note(format!(
                            "actuator voter membership {} -> {}",
                            members(old.members, self.cluster.n),
                            members(p.members, self.cluster.n)
                        ));
                    }
                    if p.failsafe && !old.failsafe {
                        self.note("actuator voter: no majority, holding last command (FAIL-SAFE)".into());
                    }
                }
                self.history.push_back(p.clone());
                while self.history.front().is_some_and(|old| old.t < p.t - HISTORY) {
                    self.history.pop_front();
                }
                self.plant = Some(p);
            }
        }
    }

    fn key(&mut self, code: KeyCode) -> std::io::Result<bool> {
        let id = self.selected;
        match code {
            KeyCode::Char('q') | KeyCode::Esc => return Ok(false),
            KeyCode::Char(c @ '1'..='4') if (c as u8 - b'1') < self.cluster.n => self.selected = c as u8 - b'1',
            KeyCode::Up => self.selected = (self.selected + self.cluster.n - 1) % self.cluster.n,
            KeyCode::Down => self.selected = (self.selected + 1) % self.cluster.n,
            KeyCode::Char('k') if self.cluster.alive(id) => {
                self.cluster.kill(id)?;
                self.replicas[id as usize] = None;
                self.partitioned[id as usize] = false;
                self.note(format!("YOU killed replica {id} (SIGKILL)"));
            }
            KeyCode::Char('r') if !self.cluster.alive(id) => {
                self.cluster.restart(id)?;
                self.note(format!("YOU restarted replica {id}: new process, no state"));
            }
            KeyCode::Char('p') if self.cluster.alive(id) => {
                let on = !self.partitioned[id as usize];
                self.partitioned[id as usize] = on;
                self.cluster.chaos(id, if on { "partition on" } else { "partition off" })?;
                self.note(format!("YOU {} replica {id}", if on { "partitioned" } else { "reconnected" }));
            }
            KeyCode::Char('c') if self.cluster.alive(id) => {
                let bit = [150, 27, 194, 101, 131][self.flips as usize % 5];
                self.flips += 1;
                self.cluster.chaos(id, &format!("flip {bit}"))?;
                self.note(format!("YOU flipped bit {bit} of replica {id}'s control state"));
            }
            KeyCode::Char('h') if self.cluster.alive(id) => {
                self.cluster.chaos(id, "hang 400")?;
                self.note(format!("YOU hung replica {id} for 400 ms"));
            }
            _ => {}
        }
        Ok(true)
    }

    fn draw(&self, frame: &mut Frame) {
        let n = self.cluster.n;
        let [header, table, voter, attitude, deflection, log, help] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Length(n as u16 + 3),
            Constraint::Length(1),
            Constraint::Min(8),
            Constraint::Length(8),
            Constraint::Length(LOG_LINES as u16 + 2),
            Constraint::Length(1),
        ])
        .areas(frame.area());

        let (t, f) = self.plant.as_ref().map_or((0.0, 0), |p| (p.t, p.frame));
        let title = format!(
            " Redundant flight control computer | {} replica processes over UDP | t = {t:6.1} s | frame {f}",
            if n == 4 { "quad: 4" } else { "triplex: 3" }
        );
        frame.render_widget(Paragraph::new(title).bold().reversed(), header);
        self.draw_replicas(frame, table);
        self.draw_voter(frame, voter);
        self.draw_plots(frame, attitude, deflection);
        let lines: Vec<Line> = self.log.iter().map(|l| Line::from(l.as_str())).collect();
        frame.render_widget(Paragraph::new(lines).block(Block::bordered().title(" events ")), log);
        let help_text = " 1-4/arrows select | k kill | r restart | p partition | c corrupt state | h hang | q quit";
        frame.render_widget(Paragraph::new(help_text).dim(), help);
    }

    fn draw_replicas(&self, frame: &mut Frame, area: Rect) {
        let n = self.cluster.n;
        let head =
            ["", "replica", "process", "mode", "members", "clock corr", "vote", "fault counters", "scrubs", "overruns"];
        let rows = (0..n).map(|id| {
            let marker = if id == self.selected { ">" } else { " " };
            let fresh = self.replicas[id as usize].as_ref().filter(|(_, at)| at.elapsed() < Duration::from_millis(500));
            let process = match (self.cluster.alive(id), self.partitioned[id as usize]) {
                (false, _) => Span::from("KILLED").red().bold(),
                (true, true) => Span::from("partitioned").yellow(),
                (true, false) => Span::from("up").green(),
            };
            let mut cells = vec![Cell::from(marker), Cell::from(format!("{id}")), Cell::from(process)];
            match fresh {
                Some((r, _)) => {
                    let color = match r.mode {
                        Mode::Active => Color::Green,
                        Mode::Shadow => Color::Yellow,
                        Mode::Integrating => Color::Cyan,
                        Mode::Listen => Color::Blue,
                    };
                    let counters: Vec<String> = (0..n as usize)
                        .map(|p| if p == id as usize { "-".into() } else { r.fault_cnt[p].to_string() })
                        .collect();
                    cells.extend([
                        Cell::from(mode_name(r.mode)).style(Style::new().fg(color).add_modifier(Modifier::BOLD)),
                        Cell::from(members(r.members, n)),
                        Cell::from(format!("{:+5.0} us", r.correction as f64 / 1000.0)),
                        Cell::from(r.verdict.clone()),
                        Cell::from(counters.join(" ")),
                        Cell::from(r.scrubs.to_string()),
                        Cell::from(r.overruns.to_string()),
                    ]);
                }
                None => cells.push(Cell::from("no telemetry").dim()),
            }
            let row = Row::new(cells);
            if id == self.selected {
                row.style(Style::new().add_modifier(Modifier::BOLD))
            } else {
                row
            }
        });
        let widths = [1, 7, 11, 12, 7, 10, 10, 14, 6, 8].map(Constraint::Length);
        let table = Table::new(rows, widths)
            .header(Row::new(head).dim())
            .block(Block::bordered().title(" what each replica believes "));
        frame.render_widget(table, area);
    }

    fn draw_voter(&self, frame: &mut Frame, area: Rect) {
        let Some(p) = &self.plant else {
            frame.render_widget(Paragraph::new(" waiting for the plant..."), area);
            return;
        };
        let status = if p.failsafe {
            Span::from(" FAIL-SAFE: no majority, holding last command ").white().on_red().bold()
        } else {
            Span::from(" commanding ").black().on_green()
        };
        let line = Line::from(vec![
            Span::from(" ACTUATOR VOTER  ").bold(),
            status,
            Span::from(format!(
                "  members {}   command {:+.3} deg   fail-safe episodes {}",
                members(p.members, self.cluster.n),
                p.cmd_deg,
                p.failsafes
            )),
        ]);
        frame.render_widget(Paragraph::new(line), area);
    }

    fn draw_plots(&self, frame: &mut Frame, attitude: Rect, deflection: Rect) {
        let now = self.plant.as_ref().map_or(0.0, |p| p.t);
        let series =
            |f: fn(&PlantTelemetry) -> f64| -> Vec<(f64, f64)> { self.history.iter().map(|p| (p.t, f(p))).collect() };
        let (theta, reference, delta) = (series(|p| p.theta_deg), series(|p| p.ref_deg), series(|p| p.delta_deg));
        let x_axis = || {
            Axis::default()
                .bounds([now - HISTORY, now])
                .labels([format!("{:.0} s", (now - HISTORY).max(0.0)), format!("{now:.0} s")])
                .style(Style::new().dim())
        };
        let y_axis = |lim: f64| {
            Axis::default()
                .bounds([-lim, lim])
                .labels([format!("{:.0}", -lim), "0".into(), format!("{lim:.0}")])
                .style(Style::new().dim())
        };
        let chart = Chart::new(vec![
            line("commanded", &reference, Color::DarkGray),
            line("pitch attitude", &theta, Color::Cyan),
        ])
        .block(Block::bordered().title(" pitch attitude, deg (unstable vehicle: time to double 0.41 s) "))
        .x_axis(x_axis())
        .y_axis(y_axis(2.0));
        frame.render_widget(chart, attitude);
        let chart = Chart::new(vec![line("engine deflection", &delta, Color::Yellow)])
            .block(Block::bordered().title(" engine deflection, deg (limit 5) "))
            .x_axis(x_axis())
            .y_axis(y_axis(5.0));
        frame.render_widget(chart, deflection);
    }
}

fn line<'a>(name: &'a str, data: &'a [(f64, f64)], color: Color) -> Dataset<'a> {
    Dataset::default().name(name).marker(Marker::Braille).graph_type(GraphType::Line).fg(color).data(data)
}

fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Listen => "LISTEN",
        Mode::Integrating => "INTEGRATING",
        Mode::Shadow => "SHADOW",
        Mode::Active => "ACTIVE",
    }
}

fn members(m: Members, n: u8) -> String {
    (0..n).map(|id| if m.contains(id) { char::from(b'0' + id) } else { '\u{b7}' }).collect()
}

fn main() -> std::io::Result<()> {
    match fcc_node::arg("--role", String::new()).as_str() {
        "replica" => return fcc_node::replica::run(),
        "plant" => return fcc_node::plant::run(),
        _ => {}
    }
    let n: u8 = fcc_node::arg("--n", 4);
    assert!((3..=4).contains(&n), "--n must be 3 or 4");
    let programs = Programs::multicall(&std::env::current_exe()?);
    let cluster = Cluster::launch(n, fcc_node::arg("--base-port", 47000), programs)?;
    let mut app = App {
        cluster,
        selected: 0,
        replicas: vec![None; n as usize],
        partitioned: vec![false; n as usize],
        plant: None,
        history: VecDeque::new(),
        log: VecDeque::new(),
        flips: 0,
    };
    let mut terminal = ratatui::init();
    let result = (|| -> std::io::Result<()> {
        let mut last_draw = Instant::now() - Duration::from_secs(1);
        loop {
            for _ in 0..64 {
                match app.cluster.next_telemetry() {
                    Some(telemetry) => app.absorb(telemetry),
                    None => break,
                }
            }
            while event::poll(Duration::ZERO)? {
                if let Event::Key(key) = event::read()? {
                    if key.kind == KeyEventKind::Press && !app.key(key.code)? {
                        return Ok(());
                    }
                }
            }
            if last_draw.elapsed() >= Duration::from_millis(50) {
                terminal.draw(|frame| app.draw(frame))?;
                last_draw = Instant::now();
            }
        }
    })();
    ratatui::restore();
    result
}
