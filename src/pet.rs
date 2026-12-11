pub const STEP_SECONDS: i64 = 10 * 60;
const MAX_OFFLINE_STEPS: i64 = 12 * 3600 / STEP_SECONDS;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Pet {
    pub name: String,
    pub born: i64,
    pub last_tick: i64,
    pub fullness: i64,
    pub happiness: i64,
    pub energy: i64,
    pub hygiene: i64,
    pub health: i64,
    pub sleeping: bool,
    pub last_action: i64,
    #[serde(default)]
    pub care_points: i64,
    #[serde(default)]
    pub died_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Feed,
    Play,
    Clean,
    Sleep,
    Medicine,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActionOutcome {
    pub applied: bool,
    pub message: String,
}

impl ActionOutcome {
    fn applied(message: impl Into<String>) -> Self {
        Self {
            applied: true,
            message: message.into(),
        }
    }

    fn rejected(message: impl Into<String>) -> Self {
        Self {
            applied: false,
            message: message.into(),
        }
    }
}

impl Pet {
    pub fn new(name: String, now: i64) -> Self {
        Self {
            name,
            born: now,
            last_tick: now,
            fullness: 80,
            happiness: 80,
            energy: 80,
            hygiene: 80,
            health: 100,
            sleeping: false,
            last_action: now.saturating_sub(5),
            care_points: 0,
            died_at: None,
        }
    }

    pub fn sanitize(&mut self) {
        self.fullness = self.fullness.clamp(0, 100);
        self.happiness = self.happiness.clamp(0, 100);
        self.energy = self.energy.clamp(0, 100);
        self.hygiene = self.hygiene.clamp(0, 100);
        self.health = self.health.clamp(0, 100);
        self.care_points = self.care_points.max(0);
    }

    pub fn alive(&self) -> bool {
        self.health > 0
    }

    pub fn age(&self, now: i64) -> i64 {
        let until = if self.alive() {
            now
        } else {
            self.died_at.unwrap_or(self.last_tick).min(now)
        };
        until.saturating_sub(self.born).max(0)
    }

    pub fn stage(&self, now: i64) -> &'static str {
        match self.age(now) / 3600 {
            0 => "Baby",
            1..=5 => "Child",
            6..=23 => "Teen",
            _ => "Adult",
        }
    }

    pub fn bond_level(&self) -> i64 {
        1 + self.care_points.max(0) / 40
    }

    pub fn progression(&self, now: i64) -> Progression {
        let age = self.age(now);
        let care_points = self.care_points.max(0);
        let (start, end, next) = match age {
            0..3600 => (0, 3600, Some("Child")),
            3600..21600 => (3600, 21600, Some("Teen")),
            21600..86400 => (21600, 86400, Some("Adult")),
            _ => (86400, 86400, None),
        };
        Progression {
            stage: self.stage(now).into(),
            next_stage: next.map(str::to_owned),
            seconds_until_growth: if next.is_some() && self.alive() {
                Some(end - age)
            } else {
                None
            },
            growth_percent: if next.is_none() {
                100
            } else {
                ((age - start) * 100 / (end - start)).clamp(0, 100)
            },
            bond_level: self.bond_level(),
            bond_progress: care_points % 40,
            care_points,
            achievements: vec![
                Achievement {
                    title: "First little care".into(),
                    description: "Share your first helpful care action.".into(),
                    unlocked: care_points > 0,
                },
                Achievement {
                    title: "Good friends".into(),
                    description: "Reach bond level 2 together.".into(),
                    unlocked: self.bond_level() >= 2,
                },
                Achievement {
                    title: "All grown up".into(),
                    description: "Raise your buddy to adulthood.".into(),
                    unlocked: age >= 86400,
                },
            ],
        }
    }

    pub fn mood(&self) -> &'static str {
        if !self.alive() {
            "Resting in the stars"
        } else if self.sleeping {
            "Dreaming"
        } else if self.health < 40 {
            "Feeling poorly"
        } else if self.fullness < 25 {
            "Hungry"
        } else if self.energy < 25 {
            "Sleepy"
        } else if self.hygiene < 25 {
            "Needs a bath"
        } else if self.happiness < 30 {
            "Lonely"
        } else {
            "Happy to see you!"
        }
    }

    /// One simulation step per ten real minutes. Keep partial steps across saves.
    /// Long absences simulate at most twelve hours, then resume at the present.
    pub fn advance(&mut self, now: i64) -> i64 {
        if !self.alive() {
            if self.died_at.is_none() {
                self.died_at = Some(self.last_tick);
            }
            return 0;
        }
        if now < self.last_action {
            self.last_action = now.saturating_sub(5);
        }
        let elapsed = now.saturating_sub(self.last_tick).max(0);
        let steps = (elapsed / STEP_SECONDS).min(MAX_OFFLINE_STEPS);
        for step in 0..steps {
            if !self.alive() {
                break;
            }
            self.fullness = self
                .fullness
                .saturating_sub(if self.sleeping { 1 } else { 2 })
                .clamp(0, 100);
            self.happiness = self.happiness.saturating_sub(1).clamp(0, 100);
            self.hygiene = self.hygiene.saturating_sub(1).clamp(0, 100);
            self.energy = if self.sleeping {
                self.energy.max(0).saturating_add(6).min(100)
            } else {
                self.energy.saturating_sub(1).clamp(0, 100)
            };
            let damage = [self.fullness, self.hygiene, self.energy]
                .iter()
                .filter(|&&stat| stat <= 0)
                .count() as i64
                * 3;
            self.health = self.health.saturating_sub(damage).clamp(0, 100);
            if !self.alive() {
                self.died_at = Some(
                    self.last_tick
                        .saturating_add((step + 1).saturating_mul(STEP_SECONDS)),
                );
            }
            if damage == 0 && self.fullness >= 60 && self.hygiene >= 60 {
                self.health = self.health.saturating_add(1).min(100);
            }
        }
        if steps > 0 {
            self.last_tick = now - elapsed % STEP_SECONDS;
        }
        steps
    }

    pub fn act(&mut self, action: Action, now: i64) -> ActionOutcome {
        if !self.alive() {
            return ActionOutcome::rejected("Your buddy has passed away. You can hatch a new egg.");
        }
        if matches!(action, Action::Sleep) {
            self.sleeping = !self.sleeping;
            return ActionOutcome::applied(if self.sleeping {
                "Tucked in. Sweet dreams!"
            } else {
                "Good morning, little buddy!"
            });
        }
        if self.sleeping {
            return ActionOutcome::rejected(
                "Your buddy is asleep. Wake them before offering care.",
            );
        }
        let since_last = now.saturating_sub(self.last_action);
        if (0..5).contains(&since_last) {
            return ActionOutcome::rejected(
                "Give your buddy a moment! Care actions have a 5-second cooldown.",
            );
        }
        let (message, points) = match action {
            Action::Feed => {
                if self.fullness >= 100 {
                    return ActionOutcome::rejected("Already full! Save that snack for later.");
                }
                self.fullness = self.fullness.max(0).saturating_add(25).min(100);
                self.hygiene = self.hygiene.saturating_sub(3).clamp(0, 100);
                ("Yum! A little snack makes a big difference.", 4)
            }
            Action::Play => {
                if self.happiness >= 100 {
                    return ActionOutcome::rejected(
                        "Already full of joy! Save the next game for later.",
                    );
                }
                if self.energy < 15 {
                    return ActionOutcome::rejected("Too tired to play. A nap will help.");
                }
                self.happiness = self.happiness.max(0).saturating_add(25).min(100);
                self.energy = self.energy.saturating_sub(15).clamp(0, 100);
                self.fullness = self.fullness.saturating_sub(5).clamp(0, 100);
                ("You played catch together. Best friends forever!", 6)
            }
            Action::Clean => {
                if self.hygiene >= 100 {
                    return ActionOutcome::rejected("Already squeaky clean! No bath needed yet.");
                }
                self.hygiene = 100;
                ("Splish splash! Squeaky clean.", 4)
            }
            Action::Medicine => {
                if self.health >= 100 {
                    return ActionOutcome::rejected("Your buddy is healthy. No medicine needed.");
                }
                self.health = self.health.max(0).saturating_add(25).min(100);
                self.happiness = self.happiness.saturating_sub(5).clamp(0, 100);
                ("A little medicine. Get well soon, buddy.", 4)
            }
            Action::Sleep => unreachable!(),
        };
        self.last_action = now;
        self.care_points = self.care_points.max(0).saturating_add(points);
        ActionOutcome::applied(message)
    }
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Progression {
    pub stage: String,
    pub next_stage: Option<String>,
    pub seconds_until_growth: Option<i64>,
    pub growth_percent: i64,
    pub bond_level: i64,
    pub bond_progress: i64,
    pub care_points: i64,
    pub achievements: Vec<Achievement>,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Achievement {
    pub title: String,
    pub description: String,
    pub unlocked: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn partial_steps_survive_repeated_updates() {
        let mut p = Pet::new("Mochi".into(), 1000);
        p.advance(1300);
        assert_eq!(p.advance(1601), 1);
        assert_eq!(p.last_tick, 1600);
        assert_eq!(p.fullness, 78);
        assert_eq!(p.advance(1590), 0);
    }
    #[test]
    fn sleeping_recovers_energy_but_still_needs_food() {
        let mut p = Pet::new("Mochi".into(), 1000);
        p.energy = 10;
        p.sleeping = true;
        p.advance(7000);
        assert_eq!(p.energy, 70);
        assert_eq!(p.fullness, 70);
        let outcome = p.act(Action::Feed, 7000);
        assert!(!outcome.applied);
        assert!(outcome.message.contains("asleep"));
    }
    #[test]
    fn neglect_is_terminal_and_catchup_is_bounded() {
        let mut p = Pet::new("Mochi".into(), 1000);
        p.fullness = 20;
        assert_eq!(p.advance(1000 + 86400), 72);
        assert!(!p.alive());
        assert_eq!(p.last_tick, 87400);
        let med = p.act(Action::Medicine, 87410);
        assert!(!med.applied);
        assert!(!p.alive());
        assert_eq!(p.advance(87410), 0);
        let death = p.died_at.unwrap();
        assert_eq!(p.age(200000), death - p.born);
    }
    #[test]
    fn care_has_limits_and_cooldown() {
        let mut p = Pet::new("Mochi".into(), 1000);
        assert!(p.act(Action::Feed, 1000).applied);
        assert_eq!(p.fullness, 100);
        let cooled = p.act(Action::Play, 1001);
        assert!(!cooled.applied);
        assert!(cooled.message.contains("cooldown"));
        assert_eq!(p.energy, 80);
        assert!(p.act(Action::Play, 1005).applied);
        assert_eq!(p.energy, 65);
        assert_eq!(p.happiness, 100);
    }
    #[test]
    fn a_rested_well_cared_for_buddy_can_sleep_through_the_night() {
        let mut p = Pet::new("Mochi".into(), 1000);
        p.sleeping = true;
        p.advance(1000 + 8 * 3600);
        assert!(p.alive());
        assert_eq!(p.health, 100);
        assert_eq!(p.energy, 100);
        assert_eq!(p.fullness, 32);
        assert_eq!(p.hygiene, 32);
    }

    #[test]
    fn only_helpful_care_earns_bond_points() {
        let mut p = Pet::new("Mochi".into(), 1000);
        assert!(p.act(Action::Feed, 1000).applied);
        assert_eq!(p.care_points, 4);
        assert!(!p.act(Action::Feed, 1005).applied);
        assert!(!p.act(Action::Medicine, 1010).applied);
        assert!(p.act(Action::Sleep, 1015).applied);
        assert!(p.act(Action::Sleep, 1016).applied);
        assert_eq!(p.care_points, 4);
        p.care_points = 36;
        assert!(p.act(Action::Play, 1020).applied);
        assert_eq!(p.bond_level(), 2);
        assert_eq!(p.progression(1020).bond_progress, 2);
        assert!(!p.act(Action::Play, 1025).applied);
        assert_eq!(p.care_points, 42, "Full happiness must not award points");
    }

    #[test]
    fn growth_progress_and_achievements_follow_age_and_bond() {
        let mut p = Pet::new("Mochi".into(), 1000);
        let baby = p.progression(2800);
        assert_eq!(baby.stage, "Baby");
        assert_eq!(baby.growth_percent, 50);
        assert_eq!(baby.seconds_until_growth, Some(1800));
        assert_eq!(p.progression(4600).stage, "Child");
        assert_eq!(p.progression(22600).stage, "Teen");
        p.care_points = 40;
        let adult = p.progression(87400);
        assert!(adult.next_stage.is_none());
        assert!(adult.achievements.iter().all(|a| a.unlocked));
        p.health = 0;
        p.died_at = Some(4600);
        let memorial = p.progression(200000);
        assert_eq!(memorial.stage, "Child");
        assert_eq!(memorial.seconds_until_growth, None);
        assert!(!memorial.achievements[2].unlocked);
    }

    #[test]
    fn clean_medicine_and_tired_play_outcomes() {
        let mut p = Pet::new("Mochi".into(), 1000);
        p.hygiene = 40;
        let clean = p.act(Action::Clean, 1000);
        assert!(clean.applied);
        assert_eq!(p.hygiene, 100);
        assert_eq!(p.care_points, 4);
        assert!(!p.act(Action::Clean, 1005).applied);
        assert_eq!(p.care_points, 4);

        p.health = 60;
        p.happiness = 3;
        let med = p.act(Action::Medicine, 1010);
        assert!(med.applied);
        assert_eq!(p.health, 85);
        assert_eq!(p.happiness, 0);
        assert_eq!(p.care_points, 8);
        p.health = 90;
        assert!(p.act(Action::Medicine, 1015).applied);
        assert_eq!(p.health, 100);
        assert!(!p.act(Action::Medicine, 1020).applied);

        p.happiness = 50;
        p.energy = 14;
        let tired = p.act(Action::Play, 1025);
        assert!(!tired.applied);
        assert!(tired.message.contains("Too tired"));
        assert_eq!(p.energy, 14);
        assert_eq!(p.happiness, 50);
    }

    #[test]
    fn health_recovery_and_stacked_multi_stat_damage() {
        let mut p = Pet::new("Mochi".into(), 1000);
        p.health = 80;
        p.fullness = 70;
        p.hygiene = 70;
        assert_eq!(p.advance(1600), 1);
        assert_eq!(p.health, 81);

        // No recovery when fullness or hygiene is below 60.
        p.fullness = 50;
        assert_eq!(p.advance(2200), 1);
        assert_eq!(p.health, 81);

        // Stacked multi-stat damage: fullness, hygiene, and energy all depleted -> -9 health/step.
        p.fullness = 0;
        p.hygiene = 0;
        p.energy = 0;
        assert_eq!(p.advance(2800), 1);
        assert_eq!(p.health, 72);
    }

    #[test]
    fn all_mood_branches_follow_priority_order() {
        let mut p = Pet::new("Mochi".into(), 1000);
        assert_eq!(p.mood(), "Happy to see you!");

        p.happiness = 29;
        assert_eq!(p.mood(), "Lonely");

        p.hygiene = 24;
        assert_eq!(p.mood(), "Needs a bath");

        p.energy = 24;
        assert_eq!(p.mood(), "Sleepy");

        p.fullness = 24;
        assert_eq!(p.mood(), "Hungry");

        p.health = 39;
        assert_eq!(p.mood(), "Feeling poorly");

        p.sleeping = true;
        assert_eq!(p.mood(), "Dreaming");

        p.health = 0;
        assert_eq!(p.mood(), "Resting in the stars");
    }

    #[test]
    fn backward_clock_skew_and_epoch_zero_do_not_lock_out_care() {
        let mut epoch_pet = Pet::new("Mochi".into(), 0);
        assert!(epoch_pet.act(Action::Feed, 0).applied);

        let mut p = Pet::new("Mochi".into(), 5000);
        assert!(p.act(Action::Feed, 5000).applied);
        assert_eq!(p.last_action, 5000);

        // Clock steps backward to 1000: care is not blocked and heals last_action.
        let play = p.act(Action::Play, 1000);
        assert!(play.applied);
        assert_eq!(p.last_action, 1000);

        // Backward clock skew during advance() also normalizes last_action for clients.
        p.last_action = 9000;
        p.advance(2000);
        assert_eq!(p.last_action, 1995);
    }

    #[test]
    fn dead_pet_stops_advancing_and_backfills_legacy_died_at() {
        let mut dead = Pet::new("Mochi".into(), 1000);
        dead.health = 0;
        dead.last_tick = 2500;
        dead.died_at = Some(2500);
        assert_eq!(dead.advance(10000), 0);
        assert_eq!(dead.last_tick, 2500);

        // Legacy dead pet without died_at: age uses last_tick and advance backfills died_at without moving last_tick.
        let mut legacy = Pet::new("Mochi".into(), 1000);
        legacy.health = 0;
        legacy.last_tick = 2500;
        legacy.died_at = None;
        assert_eq!(legacy.age(5000), 1500);
        assert_eq!(legacy.advance(5000), 0);
        assert_eq!(legacy.died_at, Some(2500));
        assert_eq!(legacy.last_tick, 2500);
    }

    #[test]
    fn negative_stats_and_care_points_are_clamped_safely() {
        let mut p = Pet::new("Mochi".into(), 1000);
        p.care_points = -50;
        assert_eq!(p.bond_level(), 1);
        let prog = p.progression(1000);
        assert_eq!(prog.bond_progress, 0);
        assert_eq!(prog.care_points, 0);
        assert!(!prog.achievements[0].unlocked);

        p.care_points = i64::MAX;
        assert!(p.act(Action::Feed, 1000).applied);
        assert_eq!(p.care_points, i64::MAX);

        p.sleeping = true;
        p.energy = -20;
        p.fullness = -5;
        p.hygiene = -5;
        p.health = 50;
        assert_eq!(p.advance(1600), 1);
        assert_eq!(p.energy, 6);
        assert_eq!(p.fullness, 0);
        assert_eq!(p.hygiene, 0);
        assert_eq!(p.health, 44);
    }
}
