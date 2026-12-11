use crate::{App, PetAnim};
use ratatui::{
    Frame,
    layout::{Alignment, Constraint, Layout},
    style::{Color, Style, Stylize},
    text::{Line, Span},
    widgets::{Block, Borders, Gauge, Paragraph, Wrap},
};

pub const MIN_WIDTH: u16 = 60;
pub const MIN_HEIGHT: u16 = 30;

const MINT: Color = Color::Rgb(130, 220, 185);
const MUTED: Color = Color::Rgb(139, 153, 172);
const BG: Color = Color::Rgb(20, 26, 38);
const GOLD: Color = Color::Rgb(246, 204, 122);

fn panel(title: &str) -> Block<'_> {
    Block::default()
        .borders(Borders::ALL)
        .title(format!(" {title} "))
        .border_style(Style::default().fg(Color::Rgb(61, 78, 96)))
}

fn room_lines(p: &crate::pet::Pet, anim: Option<PetAnim>, frame: u64) -> Vec<Line<'static>> {
    let alt = (frame / 2).is_multiple_of(2);
    let (roof, l1, l2, l3, floor) = if !p.alive() {
        (
            "╭───*───( + )──*───[+]╮".to_owned(),
            "│    *     /\\_/\\   *  │".to_owned(),
            "│         ( x.x )     │".to_owned(),
            "│╭──╮     /_____\\ \\_/ │".to_owned(),
            "╰─────────────────────╯".to_owned(),
        )
    } else if anim == Some(PetAnim::Sleep) || (anim.is_none() && p.sleeping) {
        let z = if (frame / 3).is_multiple_of(2) {
            "z"
        } else {
            "Z"
        };
        (
            "╭───────( C )──*───[+]╮".to_owned(),
            format!("│ ╭────╮   {z}          │"),
            "│ │(-.-)═════╮        │".to_owned(),
            "│ ╰══════════╯  \\___/ │".to_owned(),
            "╰─────────────────────╯".to_owned(),
        )
    } else {
        match anim {
            Some(PetAnim::Feed) => (
                "╭───────[ * ]──────[+]╮".to_owned(),
                if alt {
                    "│              ~   ~  │"
                } else {
                    "│               ~ ~   │"
                }
                .to_owned(),
                "│         /\\_/\\       │".to_owned(),
                if alt {
                    "│╭──╮    (^.^)  \\ooo/ │"
                } else {
                    "│╭──╮    (>.<)  \\ooo/ │"
                }
                .to_owned(),
                "╰─────────────────────╯".to_owned(),
            ),
            Some(PetAnim::Play) => (
                "╭───────[ * ]──────[+]╮".to_owned(),
                if alt {
                    "│      /\\_/\\    (@)   │"
                } else {
                    "│               (@)   │"
                }
                .to_owned(),
                if alt {
                    "│     ( ^o^ )         │"
                } else {
                    "│       /\\_/\\         │"
                }
                .to_owned(),
                if alt {
                    "│╭──╮  ~~~~~    \\___/ │"
                } else {
                    "│╭──╮  ( ^.^ )  \\___/ │"
                }
                .to_owned(),
                "╰─────────────────────╯".to_owned(),
            ),
            Some(PetAnim::Clean) => (
                "╭───────[ * ]──────[+]╮".to_owned(),
                if alt {
                    "│ o  /\\_/\\  O         │"
                } else {
                    "│ O  /\\_/\\  *         │"
                }
                .to_owned(),
                if alt {
                    "│ * ( ^.^ )  o        │"
                } else {
                    "│ o ( ^.^ )  O        │"
                }
                .to_owned(),
                "│\\_____/  ~~~~  \\___/ │".to_owned(),
                "╰─────────────────────╯".to_owned(),
            ),
            Some(PetAnim::Medicine) => (
                "╭───────[ * ]──────[+]╮".to_owned(),
                if alt {
                    "│             * /\\_/\\ │"
                } else {
                    "│             + /\\_/\\ │"
                }
                .to_owned(),
                if alt {
                    "│            + ( -.- )│"
                } else {
                    "│            * ( ^.^ )│"
                }
                .to_owned(),
                "│╭──╮   ~~~~~   \\___/ │".to_owned(),
                "╰─────────────────────╯".to_owned(),
            ),
            Some(PetAnim::Wake) => (
                "╭───────[ * ]──────[+]╮".to_owned(),
                "│  *   /\\_/\\    *     │".to_owned(),
                "│     ( ^.^ )         │".to_owned(),
                "│╭──╮ /_____\\   \\___/ │".to_owned(),
                "╰─────────────────────╯".to_owned(),
            ),
            Some(PetAnim::Pet) => (
                "╭───────[ * ]──────[+]╮".to_owned(),
                if alt {
                    "│  <3  /\\_/\\   <3     │"
                } else {
                    "│   *  /\\_/\\    *     │"
                }
                .to_owned(),
                "│     ( ^.^ )         │".to_owned(),
                "│╭──╮  ~~~~~    \\___/ │".to_owned(),
                "╰─────────────────────╯".to_owned(),
            ),
            Some(PetAnim::Sleep) => unreachable!(),
            None => {
                let step = [0usize, 1, 2, 1][((frame / 8) % 4) as usize];
                let pad_l = " ".repeat(step);
                let pad_r = " ".repeat(2 - step);
                let eyes = if frame.is_multiple_of(24) { "-" } else { "o" };
                let mouth = if p.health < 40 || p.happiness < 30 {
                    "~"
                } else if p.fullness < 25 {
                    "o"
                } else {
                    "w"
                };
                let rug = if p.hygiene < 25 { ".~.~." } else { "~~~~~" };
                let bounce = (frame / 4).is_multiple_of(2);
                (
                    "╭───────[ * ]──────[+]╮".to_owned(),
                    if bounce {
                        format!("│      {pad_l}/\\_/\\{pad_r}        │")
                    } else {
                        "│                     │".to_owned()
                    },
                    if bounce {
                        format!("│     {pad_l}({eyes} {mouth} {eyes}){pad_r}       │")
                    } else {
                        format!("│      {pad_l}/\\_/\\{pad_r}        │")
                    },
                    if bounce {
                        format!("│╭──╮  {rug}    \\___/ │")
                    } else {
                        format!("│╭──╮ {pad_l}({eyes} {mouth} {eyes}){pad_r} \\___/ │")
                    },
                    "╰─────────────────────╯".to_owned(),
                )
            }
        }
    };
    let color = if !p.alive() { MUTED } else { MINT };
    vec![
        Line::from(roof).fg(color),
        Line::from(l1).fg(color),
        Line::from(l2).fg(color),
        Line::from(l3).fg(color),
        Line::from(floor).fg(color),
    ]
}

pub fn draw(f: &mut Frame, app: &App, now: i64) {
    let area = f.area();
    f.render_widget(
        Block::default().style(Style::default().bg(BG).fg(Color::White)),
        area,
    );
    if area.width < MIN_WIDTH || area.height < MIN_HEIGHT {
        f.render_widget(
            Paragraph::new(
                "TAMA BUDDY\n\nPlease resize to at least 60 × 30.\nYour buddy is still being cared for.\nEsc / Ctrl+C to quit.",
            )
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true }),
            area,
        );
        return;
    }

    let [header, body, actions, message, footer] = Layout::vertical([
        Constraint::Length(3),
        Constraint::Min(15),
        Constraint::Length(3),
        Constraint::Length(4),
        Constraint::Length(1),
    ])
    .margin(1)
    .areas(area);

    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(" TAMA BUDDY ", Style::default().fg(MINT).bold()),
            Span::styled(
                " / a little life, a little love",
                Style::default().fg(MUTED),
            ),
        ]))
        .block(
            Block::default()
                .borders(Borders::BOTTOM)
                .border_style(Style::default().fg(MUTED)),
        ),
        header,
    );

    if app.naming {
        let hint = if app.pet.is_some() {
            "Enter to hatch · Esc to cancel · blank = Mochi"
        } else {
            "Enter to hatch · Esc to quit · blank = Mochi"
        };
        f.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from("A new friendship is waiting.").fg(MINT).bold(),
                Line::from(""),
                Line::from("  ╭─────[ * ]─────[+]╮  "),
                Line::from("  │      .-''-.      │  "),
                Line::from("  │     / .  . \\     │  "),
                Line::from("  │    |   __   |    │  "),
                Line::from("  │   ╭──────────╮   │  "),
                Line::from("  ╰───┴──────────┴───╯  "),
                Line::from(""),
                Line::from("What should we call your buddy?"),
                Line::from(""),
                Line::from(format!("> {}_", app.name)).fg(GOLD),
                Line::from(hint).fg(MUTED),
            ])
            .alignment(Alignment::Center)
            .block(panel("THE NURSERY")),
            body,
        );
    } else if let Some(p) = &app.pet {
        let [left, right] =
            Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)])
                .areas(body);
        let [habitat, journal] =
            Layout::vertical([Constraint::Min(11), Constraint::Length(6)]).areas(left);
        let age = p.age(now) / 60;
        let stage = app
            .progression
            .as_ref()
            .map(|pr| pr.stage.as_str())
            .unwrap_or_else(|| p.stage(now));
        let mut art = room_lines(p, app.active_anim, app.frame);
        art.extend([
            Line::from(""),
            Line::from(p.name.as_str()).fg(GOLD).bold(),
            Line::from(format!(
                "{stage} · {}h {}m · Bond {}",
                age / 60,
                age % 60,
                p.bond_level()
            ))
            .fg(MUTED),
            Line::from(p.mood()).fg(if p.health < 40 { Color::LightRed } else { MINT }),
        ]);
        f.render_widget(
            Paragraph::new(art)
                .alignment(Alignment::Center)
                .block(panel("HOME SWEET HOME")),
            habitat,
        );

        let history: Vec<Line> = if app.events.is_empty() {
            vec![Line::from(" · Your story is just beginning.").fg(MUTED)]
        } else {
            app.events
                .iter()
                .take(4)
                .map(|e| Line::from(format!(" · {e}")).fg(MUTED))
                .collect()
        };
        f.render_widget(
            Paragraph::new(history)
                .wrap(Wrap { trim: true })
                .block(panel("LITTLE MEMORIES")),
            journal,
        );

        let inner = panel("WELLBEING").inner(right);
        f.render_widget(panel("WELLBEING"), right);
        let rows = Layout::vertical([Constraint::Length(3); 5])
            .horizontal_margin(1)
            .split(inner);
        for (i, (label, value)) in [
            ("Fullness", p.fullness),
            ("Happiness", p.happiness),
            ("Energy", p.energy),
            ("Hygiene", p.hygiene),
            ("Health", p.health),
        ]
        .iter()
        .enumerate()
        {
            let color = if *value < 25 {
                Color::LightRed
            } else if *value < 50 {
                GOLD
            } else {
                MINT
            };
            f.render_widget(
                Gauge::default()
                    .block(Block::default().title(*label))
                    .gauge_style(Style::default().fg(color).bg(Color::Rgb(40, 48, 62)))
                    .percent((*value).clamp(0, 100) as u16)
                    .label(format!("{value}/100")),
                rows[i],
            );
        }
    } else {
        f.render_widget(
            Paragraph::new(vec![
                Line::from(""),
                Line::from("Waiting for a new egg…").fg(MINT).bold(),
                Line::from(""),
                Line::from("No buddy is currently active in the backend.").fg(MUTED),
            ])
            .alignment(Alignment::Center)
            .block(panel("THE NURSERY")),
            body,
        );
    }

    let action_line = if app.naming {
        Line::from(Span::styled(
            " Type a name and press Enter to hatch your buddy ",
            Style::default().fg(MUTED),
        ))
    } else if app.pet.as_ref().is_some_and(|p| !p.alive()) {
        Line::from(Span::styled(
            " [R] Welcome a new buddy ",
            Style::default().fg(BG).bg(GOLD).bold(),
        ))
    } else {
        let sleep_label = if app.pet.as_ref().is_some_and(|p| p.sleeping) {
            "[S] Wake"
        } else {
            "[S] Sleep"
        };
        let labels = ["[F] Feed", "[P] Play", "[C] Clean", sleep_label, "[M] Meds"];
        let spans: Vec<Span> = labels
            .iter()
            .enumerate()
            .map(|(i, label)| {
                Span::styled(
                    format!(" {label} "),
                    if app.selected == i {
                        Style::default().fg(BG).bg(MINT).bold()
                    } else {
                        Style::default().fg(MUTED)
                    },
                )
            })
            .collect();
        Line::from(spans)
    };
    f.render_widget(
        Paragraph::new(action_line)
            .alignment(Alignment::Center)
            .block(panel("CARE")),
        actions,
    );

    f.render_widget(
        Paragraph::new(app.message.as_str())
            .wrap(Wrap { trim: true })
            .style(Style::default().fg(GOLD))
            .block(panel("A MOMENT TOGETHER")),
        message,
    );

    let footer_text = if app.naming {
        if app.pet.is_some() {
            "Type name · Enter hatch · Esc cancel · Ctrl+C quit"
        } else {
            "Type name · Enter hatch · Esc / Ctrl+C quit"
        }
    } else if app.pet.as_ref().is_some_and(|p| !p.alive()) {
        "R new buddy · Q/Esc quit · Backend autosave"
    } else {
        "← → select · Enter act · E pet · Q/Esc quit"
    };
    f.render_widget(
        Paragraph::new(footer_text)
            .alignment(Alignment::Center)
            .fg(MUTED),
        footer,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    fn render_to_string(app: &App, w: u16, h: u16, now: i64) -> String {
        let mut terminal = Terminal::new(TestBackend::new(w, h)).unwrap();
        terminal.draw(|f| draw(f, app, now)).unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|c| c.symbol())
            .collect()
    }

    fn base_app() -> App {
        App {
            pet: None,
            progression: None,
            name: String::new(),
            naming: true,
            selected: 0,
            message: "Hello".into(),
            events: vec![],
            frame: 0,
            server_offset: 0,
            active_anim: None,
            anim_ticks: 0,
        }
    }

    #[test]
    fn draws_nursery_dashboard_and_small_terminal() {
        let mut app = base_app();
        for (w, h) in [(80, 32), (60, 30), (30, 10), (80, 24)] {
            let nursery = render_to_string(&app, w, h, 1000);
            if w < MIN_WIDTH || h < MIN_HEIGHT {
                assert!(nursery.contains("resize"));
            } else {
                assert!(nursery.contains("THE NURSERY"));
                assert!(!nursery.contains("Q/Esc quit"));
            }

            app.naming = false;
            let mut pet = crate::pet::Pet::new("Mochi".into(), 1000);
            pet.health = 95;
            app.pet = Some(pet);
            app.events = vec!["Mochi hatched! A tiny friendship begins.".into()];
            app.message = "Give your buddy a moment! Care actions have a 5-second cooldown.".into();

            let dashboard = render_to_string(&app, w, h, 1000);
            if w < MIN_WIDTH || h < MIN_HEIGHT {
                assert!(dashboard.contains("resize"));
            } else {
                assert!(dashboard.contains("Mochi"));
                assert!(dashboard.contains("Health"));
                assert!(dashboard.contains("95/100"));
                assert!(dashboard.contains("5-second"));
                assert!(dashboard.contains("cooldown."));
                assert!(dashboard.contains("Mochi hatched!"));
            }
            app.naming = true;
            app.pet = None;
        }
    }

    #[test]
    fn draws_sleeping_dead_replacing_and_missing_pet_states() {
        let mut app = base_app();
        app.naming = false;

        // Fallback when !naming && pet.is_none()
        let empty = render_to_string(&app, 80, 32, 1000);
        assert!(empty.contains("Waiting for a new egg"));

        // Sleeping state shows [S] Wake and Dreaming
        let mut pet = crate::pet::Pet::new("Mochi".into(), 1000);
        pet.sleeping = true;
        app.pet = Some(pet.clone());
        let sleeping = render_to_string(&app, 80, 32, 1000);
        assert!(sleeping.contains("[S] Wake"));
        assert!(sleeping.contains("Dreaming"));

        // Dead state shows [R] hint and Resting in the stars
        pet.sleeping = false;
        pet.health = 0;
        pet.died_at = Some(1600);
        app.pet = Some(pet);
        let dead = render_to_string(&app, 80, 32, 2000);
        assert!(dead.contains("[R] Welcome a new buddy"));
        assert!(dead.contains("R new buddy"));
        assert!(dead.contains("Resting in the stars"));

        // Replacing dead pet shows Esc cancel hint
        app.naming = true;
        let replacing = render_to_string(&app, 80, 32, 2000);
        assert!(replacing.contains("Esc to cancel"));
        assert!(replacing.contains("Esc cancel"));
    }

    #[test]
    fn draws_cozy_room_and_all_pet_animations_at_min_size() {
        let mut app = base_app();
        app.naming = false;
        let mut pet = crate::pet::Pet::new("Mochi".into(), 1000);
        pet.hygiene = 20;
        app.pet = Some(pet);

        for anim in [
            None,
            Some(PetAnim::Feed),
            Some(PetAnim::Play),
            Some(PetAnim::Clean),
            Some(PetAnim::Sleep),
            Some(PetAnim::Wake),
            Some(PetAnim::Medicine),
            Some(PetAnim::Pet),
        ] {
            app.active_anim = anim;
            let rendered = render_to_string(&app, MIN_WIDTH, MIN_HEIGHT, 1000);
            assert!(rendered.contains("Mochi"));
            assert!(rendered.contains("Baby"));
            assert!(rendered.contains("[+]"));
            assert!(rendered.contains("E pet"));
        }
    }
}
