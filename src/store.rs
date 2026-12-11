use crate::pet::{Action, Pet, STEP_SECONDS};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use std::path::Path;

#[derive(Debug, PartialEq)]
pub enum HatchOutcome {
    Hatched { pet: Pet, message: String },
    AlreadyAlive(Pet),
}

#[derive(Debug, PartialEq)]
pub struct CareOutcome {
    pub pet: Option<Pet>,
    pub message: Option<String>,
    pub applied: bool,
}

struct OperationOutcome {
    message: Option<String>,
    record_event: bool,
    applied: bool,
}

fn append_message(existing: &mut Option<String>, addition: &str) {
    let addition = addition.trim();
    if addition.is_empty() {
        return;
    }
    match existing {
        Some(current) if !current.is_empty() => {
            current.push(' ');
            current.push_str(addition);
        }
        _ => *existing = Some(addition.to_owned()),
    }
}

pub struct Store {
    connection: Connection,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).context("Could not create save directory")?;
        }
        let connection = Connection::open(path).context("Could not open SQLite save")?;
        Self::initialize(connection)
    }

    fn schema_ready(connection: &Connection) -> Result<bool> {
        let mut table_stmt = connection.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name IN ('pet', 'events')",
        )?;
        let tables: Vec<String> = table_stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if !tables.iter().any(|t| t == "pet") || !tables.iter().any(|t| t == "events") {
            return Ok(false);
        }
        let mut col_stmt = connection.prepare("PRAGMA table_info(pet)")?;
        let columns: Vec<String> = col_stmt
            .query_map([], |r| r.get(1))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(columns.iter().any(|c| c == "care_points") && columns.iter().any(|c| c == "died_at"))
    }

    fn ensure_wal(connection: &Connection) -> Result<()> {
        let mode: String = connection.pragma_query_value(None, "journal_mode", |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") && !mode.eq_ignore_ascii_case("memory") {
            connection.execute_batch("PRAGMA journal_mode=WAL;")?;
        }
        Ok(())
    }

    fn initialize(mut connection: Connection) -> Result<Self> {
        connection.busy_timeout(std::time::Duration::from_secs(3))?;
        let version: i64 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
        anyhow::ensure!(
            version <= 2,
            "This save was created by a newer version of Tama Buddy."
        );
        if version == 2 && Self::schema_ready(&connection)? {
            Self::ensure_wal(&connection)?;
            return Ok(Self { connection });
        }
        Self::ensure_wal(&connection)?;
        let migration = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let locked_version: i64 =
            migration.pragma_query_value(None, "user_version", |r| r.get(0))?;
        anyhow::ensure!(
            locked_version <= 2,
            "This save was created by a newer version of Tama Buddy."
        );
        migration.execute_batch(
            "CREATE TABLE IF NOT EXISTS pet (
                id INTEGER PRIMARY KEY CHECK(id = 1),
                name TEXT NOT NULL,
                born INTEGER NOT NULL,
                last_tick INTEGER NOT NULL,
                fullness INTEGER NOT NULL CHECK(fullness BETWEEN 0 AND 100),
                happiness INTEGER NOT NULL CHECK(happiness BETWEEN 0 AND 100),
                energy INTEGER NOT NULL CHECK(energy BETWEEN 0 AND 100),
                hygiene INTEGER NOT NULL CHECK(hygiene BETWEEN 0 AND 100),
                health INTEGER NOT NULL CHECK(health BETWEEN 0 AND 100),
                sleeping INTEGER NOT NULL CHECK(sleeping IN (0, 1)),
                last_action INTEGER NOT NULL,
                care_points INTEGER NOT NULL DEFAULT 0 CHECK(care_points >= 0),
                died_at INTEGER
            );
            CREATE TABLE IF NOT EXISTS events (
                id INTEGER PRIMARY KEY,
                at INTEGER NOT NULL,
                message TEXT NOT NULL
            );",
        )?;
        let columns: Vec<String> = {
            let mut statement = migration.prepare("PRAGMA table_info(pet)")?;
            statement
                .query_map([], |r| r.get(1))?
                .collect::<rusqlite::Result<_>>()?
        };
        if !columns.iter().any(|c| c == "care_points") {
            migration.execute_batch(
                "ALTER TABLE pet ADD COLUMN care_points INTEGER NOT NULL DEFAULT 0 CHECK(care_points >= 0);",
            )?;
        }
        if !columns.iter().any(|c| c == "died_at") {
            migration.execute_batch("ALTER TABLE pet ADD COLUMN died_at INTEGER;")?;
        }
        if locked_version < 2 {
            migration.execute_batch(
                "UPDATE pet SET died_at = last_tick WHERE health <= 0 AND died_at IS NULL;
                 PRAGMA user_version = 2;",
            )?;
        }
        migration.commit()?;
        Ok(Self { connection })
    }

    fn load(connection: &Connection) -> Result<Option<Pet>> {
        let mut pet = connection
            .query_row(
                "SELECT name,born,last_tick,fullness,happiness,energy,hygiene,health,sleeping,last_action,care_points,died_at FROM pet WHERE id=1",
                [],
                |r| {
                    Ok(Pet {
                        name: r.get(0)?,
                        born: r.get(1)?,
                        last_tick: r.get(2)?,
                        fullness: r.get(3)?,
                        happiness: r.get(4)?,
                        energy: r.get(5)?,
                        hygiene: r.get(6)?,
                        health: r.get(7)?,
                        sleeping: r.get(8)?,
                        last_action: r.get(9)?,
                        care_points: r.get(10)?,
                        died_at: r.get(11)?,
                    })
                },
            )
            .optional()?;
        if let Some(p) = &mut pet {
            p.sanitize();
        }
        Ok(pet)
    }

    fn save_pet(tx: &Connection, pet: &Pet) -> Result<()> {
        tx.execute(
            "INSERT INTO pet(id,name,born,last_tick,fullness,happiness,energy,hygiene,health,sleeping,last_action,care_points,died_at) VALUES(1,?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
            ON CONFLICT(id) DO UPDATE SET name=excluded.name,born=excluded.born,
            last_tick=excluded.last_tick,fullness=excluded.fullness,happiness=excluded.happiness,
            energy=excluded.energy,hygiene=excluded.hygiene,health=excluded.health,
            sleeping=excluded.sleeping,last_action=excluded.last_action,care_points=excluded.care_points,died_at=excluded.died_at",
            params![
                pet.name,
                pet.born,
                pet.last_tick,
                pet.fullness,
                pet.happiness,
                pet.energy,
                pet.hygiene,
                pet.health,
                pet.sleeping,
                pet.last_action,
                pet.care_points,
                pet.died_at
            ],
        )?;
        Ok(())
    }

    fn append_events(tx: &Connection, events: &[String], now: i64) -> Result<()> {
        if events.is_empty() {
            return Ok(());
        }
        for message in events {
            tx.execute(
                "INSERT INTO events(at,message) VALUES(?1,?2)",
                params![now, message],
            )?;
        }
        tx.execute(
            "DELETE FROM events WHERE id NOT IN (SELECT id FROM events ORDER BY id DESC LIMIT 50)",
            [],
        )?;
        Ok(())
    }

    // Lock BEFORE reading, so backend ticks and TUI actions always use the latest
    // committed state. Never write a cached UI snapshot back to the database.
    fn update(
        &mut self,
        now: i64,
        operation: impl FnOnce(&mut Option<Pet>) -> OperationOutcome,
    ) -> Result<(Option<Pet>, Option<String>, bool)> {
        let tx = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut pet = Self::load(&tx)?;
        let original = pet.clone();
        let mut message = None;
        let mut events = Vec::new();
        let mut died_during_advance = false;

        if let Some(p) = &mut pet {
            let alive = p.alive();
            let previous_stage = p.stage(p.last_tick);
            p.advance(now);
            if p.alive() && p.stage(p.last_tick) != previous_stage {
                let stage = p.stage(now);
                let article = if stage == "Adult" { "an" } else { "a" };
                let growth = format!("{} grew into {article} {stage}!", p.name);
                events.push(growth.clone());
                append_message(&mut message, &growth);
            }
            if alive && !p.alive() {
                died_during_advance = true;
                let farewell =
                    "Your buddy is resting in the stars. A new egg is waiting.".to_owned();
                events.push(farewell.clone());
                append_message(&mut message, &farewell);
            }
        }

        let outcome = operation(&mut pet);
        if let Some(action_message) = outcome.message {
            if outcome.record_event {
                events.push(action_message.clone());
            }
            if outcome.applied || !died_during_advance {
                append_message(&mut message, &action_message);
            }
        }

        if let Some(p) = &pet
            && original
                .as_ref()
                .is_some_and(|old| old.born == p.born && old.bond_level() < p.bond_level())
        {
            let milestone = format!(
                "{} reached bond level {}. Growing closer, one little moment at a time!",
                p.name,
                p.bond_level()
            );
            events.push(milestone.clone());
            append_message(&mut message, &milestone);
        }

        if pet != original
            && let Some(p) = &pet
        {
            Self::save_pet(&tx, p)?;
        }
        Self::append_events(&tx, &events, now)?;
        tx.commit()?;
        Ok((pet, message, outcome.applied))
    }

    pub fn refresh(&mut self, now: i64) -> Result<(Option<Pet>, Option<String>)> {
        let current = Self::load(&self.connection)?;
        let needs_update = current.as_ref().is_some_and(|p| {
            (!p.alive() && p.died_at.is_none())
                || (p.alive()
                    && (now.saturating_sub(p.last_tick) >= STEP_SECONDS || now < p.last_action))
        });
        if !needs_update {
            return Ok((current, None));
        }
        let (pet, message, _) = self.update(now, |_| OperationOutcome {
            message: None,
            record_event: false,
            applied: false,
        })?;
        Ok((pet, message))
    }

    pub fn care(&mut self, action: Action, now: i64) -> Result<CareOutcome> {
        let (pet, message, applied) = self.update(now, |pet| match pet {
            Some(p) => {
                let outcome = p.act(action, now);
                OperationOutcome {
                    message: Some(outcome.message),
                    record_event: outcome.applied,
                    applied: outcome.applied,
                }
            }
            None => OperationOutcome {
                message: Some("Hatch a buddy first.".into()),
                record_event: false,
                applied: false,
            },
        })?;
        Ok(CareOutcome {
            pet,
            message,
            applied,
        })
    }

    pub fn hatch(&mut self, name: String, now: i64) -> Result<HatchOutcome> {
        let (pet, message, hatched) = self.update(now, |pet| {
            if pet.as_ref().is_some_and(Pet::alive) {
                return OperationOutcome {
                    message: None,
                    record_event: false,
                    applied: false,
                };
            }
            let message = format!("{name} hatched! A tiny friendship begins.");
            *pet = Some(Pet::new(name, now));
            OperationOutcome {
                message: Some(message),
                record_event: true,
                applied: true,
            }
        })?;
        let pet = pet.context("Pet missing after hatch")?;
        if hatched {
            Ok(HatchOutcome::Hatched {
                pet,
                message: message.unwrap_or_default(),
            })
        } else {
            Ok(HatchOutcome::AlreadyAlive(pet))
        }
    }

    pub fn events(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .connection
            .prepare("SELECT message FROM events ORDER BY id DESC LIMIT 5")?;
        Ok(stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn save_with_event(store: &Store, pet: &Pet, event: Option<&str>, now: i64) -> Result<()> {
        Store::save_pet(&store.connection, pet)?;
        if let Some(msg) = event {
            Store::append_events(&store.connection, &[msg.to_owned()], now)?;
        }
        Ok(())
    }

    #[test]
    fn sqlite_roundtrip_replacement_and_event_retention() -> Result<()> {
        let store = Store::open(Path::new(":memory:"))?;
        assert!(Store::load(&store.connection)?.is_none());
        let mut p = Pet::new("もち ' Mochi".into(), 1000);
        p.sleeping = true;
        save_with_event(&store, &p, Some("Hatched!"), 1000)?;
        assert_eq!(Store::load(&store.connection)?.as_ref(), Some(&p));
        for i in 0..60 {
            p = Pet::new(format!("Buddy {i}"), 2000 + i);
            save_with_event(&store, &p, Some(&format!("Event {i}")), 2000 + i)?;
        }
        assert_eq!(Store::load(&store.connection)?.as_ref(), Some(&p));
        let recent = store.events()?;
        assert_eq!(recent.len(), 5);
        assert_eq!(recent[0], "Event 59");
        assert_eq!(recent[4], "Event 55");
        let count: i64 = store
            .connection
            .query_row("SELECT count(*) FROM events", [], |r| r.get(0))?;
        assert_eq!(count, 50);
        Ok(())
    }

    #[test]
    fn existing_save_migrates_without_replacing_the_pet() -> Result<()> {
        let store = Store::open(Path::new(":memory:"))?;
        let pet = Pet::new("Old friend".into(), 1000);
        save_with_event(&store, &pet, Some("An old memory"), 1000)?;
        store.connection.execute_batch(
            "ALTER TABLE pet DROP COLUMN care_points;
            ALTER TABLE pet DROP COLUMN died_at; PRAGMA user_version=1;",
        )?;
        let migrated = Store::initialize(store.connection)?;
        assert_eq!(Store::load(&migrated.connection)?, Some(pet));
        assert_eq!(migrated.events()?[0], "An old memory");
        let version: i64 = migrated
            .connection
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        assert_eq!(version, 2);
        Ok(())
    }

    #[test]
    fn migrates_dead_v1_pet_and_backfills_died_at() -> Result<()> {
        let connection = Connection::open_in_memory()?;
        connection.execute_batch(
            "CREATE TABLE pet (
                id INTEGER PRIMARY KEY CHECK(id = 1), name TEXT NOT NULL,
                born INTEGER NOT NULL, last_tick INTEGER NOT NULL,
                fullness INTEGER NOT NULL, happiness INTEGER NOT NULL,
                energy INTEGER NOT NULL, hygiene INTEGER NOT NULL,
                health INTEGER NOT NULL, sleeping INTEGER NOT NULL,
                last_action INTEGER NOT NULL);
            CREATE TABLE events (id INTEGER PRIMARY KEY, at INTEGER NOT NULL, message TEXT NOT NULL);
            INSERT INTO pet VALUES(1, 'Mochi', 1000, 3400, 0, 10, 20, 30, 0, 0, 2000);
            PRAGMA user_version = 1;",
        )?;
        let migrated = Store::initialize(connection)?;
        let pet = Store::load(&migrated.connection)?.unwrap();
        assert!(!pet.alive());
        assert_eq!(pet.died_at, Some(3400));
        assert_eq!(pet.care_points, 0);
        let version: i64 = migrated
            .connection
            .pragma_query_value(None, "user_version", |r| r.get(0))?;
        assert_eq!(version, 2);
        Ok(())
    }

    #[test]
    fn rejects_future_user_version() -> Result<()> {
        let connection = Connection::open_in_memory()?;
        connection.execute_batch("PRAGMA user_version = 3;")?;
        let err = Store::initialize(connection).err().unwrap();
        assert!(err.to_string().contains("newer version"));
        Ok(())
    }

    #[test]
    fn growth_and_bond_milestones_are_saved_once() -> Result<()> {
        let mut store = Store::open(Path::new(":memory:"))?;
        let mut pet = Pet::new("Mochi".into(), 1000);
        pet.care_points = 36;
        save_with_event(&store, &pet, None, 1000)?;
        let care = store.care(Action::Feed, 1000)?;
        assert!(care.applied);
        assert!(care.message.unwrap().contains("bond level 2"));
        store.refresh(4600)?;
        store.refresh(4601)?;
        let messages = store.events()?;
        assert_eq!(
            messages
                .iter()
                .filter(|m| m.contains("grew into a Child"))
                .count(),
            1
        );
        assert_eq!(
            messages
                .iter()
                .filter(|m| m.contains("bond level 2"))
                .count(),
            1
        );
        Ok(())
    }

    #[test]
    fn growth_and_care_messages_combine_and_use_an_adult() -> Result<()> {
        let mut store = Store::open(Path::new(":memory:"))?;
        let mut pet = Pet::new("Mochi".into(), 1000);
        pet.last_tick = 1000 + 85800; // 23h 50m (Teen)
        pet.fullness = 60;
        save_with_event(&store, &pet, None, pet.last_tick)?;

        let care = store.care(Action::Feed, 1000 + 86400)?;
        assert!(care.applied);
        let msg = care.message.unwrap();
        assert!(msg.contains("Mochi grew into an Adult!"), "got: {msg}");
        assert!(msg.contains("Yum!"), "got: {msg}");

        let events = store.events()?;
        assert!(events.iter().any(|e| e == "Mochi grew into an Adult!"));
        assert!(events.iter().any(|e| e.contains("Yum!")));
        Ok(())
    }

    #[test]
    fn hatch_returns_already_alive_without_polluting_events_and_replaces_dead() -> Result<()> {
        let mut store = Store::open(Path::new(":memory:"))?;
        let first = store.hatch("Mochi".into(), 1000)?;
        assert!(matches!(first, HatchOutcome::Hatched { .. }));
        assert_eq!(store.events()?.len(), 1);

        let conflict = store.hatch("Nori".into(), 1005)?;
        match conflict {
            HatchOutcome::AlreadyAlive(pet) => assert_eq!(pet.name, "Mochi"),
            HatchOutcome::Hatched { .. } => panic!("expected AlreadyAlive"),
        }
        // Rejected hatch must not add any event.
        assert_eq!(store.events()?.len(), 1);

        // Kill pet and verify replacement succeeds.
        store
            .connection
            .execute("UPDATE pet SET health = 0, died_at = 1010", [])?;
        let replacement = store.hatch("Nori".into(), 1020)?;
        match replacement {
            HatchOutcome::Hatched { pet, message } => {
                assert_eq!(pet.name, "Nori");
                assert!(pet.alive());
                assert!(message.contains("Nori hatched!"));
            }
            HatchOutcome::AlreadyAlive(_) => panic!("expected replacement hatch"),
        }
        assert_eq!(store.events()?.len(), 2);
        Ok(())
    }

    #[test]
    fn care_without_pet_and_rejected_care_do_not_pollute_events() -> Result<()> {
        let mut store = Store::open(Path::new(":memory:"))?;
        let empty = store.care(Action::Feed, 1000)?;
        assert!(empty.pet.is_none());
        assert!(!empty.applied);
        assert_eq!(empty.message.as_deref(), Some("Hatch a buddy first."));
        assert!(store.events()?.is_empty());

        store.hatch("Mochi".into(), 1000)?;
        assert_eq!(store.events()?.len(), 1);

        let fed = store.care(Action::Feed, 1000)?;
        assert!(fed.applied);
        assert_eq!(store.events()?.len(), 2);

        // Cooldown rejection must not add an event.
        let cooled = store.care(Action::Play, 1001)?;
        assert!(!cooled.applied);
        assert!(cooled.message.unwrap().contains("cooldown"));
        assert_eq!(store.events()?.len(), 2);

        // Already-full rejection after cooldown must not add an event.
        let full = store.care(Action::Feed, 1006)?;
        assert!(!full.applied);
        assert!(full.message.unwrap().contains("Already full"));
        assert_eq!(store.events()?.len(), 2);
        Ok(())
    }

    #[test]
    fn death_milestone_persists_once_and_suppresses_redundant_care_message() -> Result<()> {
        let mut store = Store::open(Path::new(":memory:"))?;
        let mut pet = Pet::new("Mochi".into(), 1000);
        pet.fullness = 0;
        pet.health = 1;
        save_with_event(&store, &pet, Some("Hatched"), 1000)?;

        // Pet dies during advance() inside care(): only one death event is persisted,
        // and the rejected "passed away" care message is suppressed.
        let care = store.care(Action::Feed, 1600)?;
        assert!(!care.applied);
        assert!(!care.pet.unwrap().alive());
        let msg = care.message.unwrap();
        assert!(msg.contains("resting in the stars"), "got: {msg}");
        assert!(!msg.contains("passed away"), "got: {msg}");

        let events = store.events()?;
        assert_eq!(events.len(), 2);
        assert!(events[0].contains("resting in the stars"));

        // Subsequent care on already-dead pet does not add another event,
        // and does return the "passed away" guidance message.
        let after = store.care(Action::Feed, 1610)?;
        assert!(!after.applied);
        assert!(after.message.unwrap().contains("passed away"));
        assert_eq!(store.events()?.len(), 2);
        Ok(())
    }

    #[test]
    fn load_clamps_out_of_range_stats_and_negative_care_points() -> Result<()> {
        // Simulate a v1 table without CHECK constraints containing corrupted values.
        let connection = Connection::open_in_memory()?;
        connection.execute_batch(
            "CREATE TABLE pet (
                id INTEGER PRIMARY KEY CHECK(id = 1), name TEXT NOT NULL,
                born INTEGER NOT NULL, last_tick INTEGER NOT NULL,
                fullness INTEGER NOT NULL, happiness INTEGER NOT NULL,
                energy INTEGER NOT NULL, hygiene INTEGER NOT NULL,
                health INTEGER NOT NULL, sleeping INTEGER NOT NULL,
                last_action INTEGER NOT NULL, care_points INTEGER NOT NULL,
                died_at INTEGER);
            CREATE TABLE events (id INTEGER PRIMARY KEY, at INTEGER NOT NULL, message TEXT NOT NULL);
            INSERT INTO pet VALUES(1, 'Mochi', 1000, 1000, 150, -5, 200, -10, 120, 0, 995, -42, NULL);
            PRAGMA user_version = 2;",
        )?;
        let store = Store::initialize(connection)?;
        let pet = Store::load(&store.connection)?.unwrap();
        assert_eq!(pet.fullness, 100);
        assert_eq!(pet.happiness, 0);
        assert_eq!(pet.energy, 100);
        assert_eq!(pet.hygiene, 0);
        assert_eq!(pet.health, 100);
        assert_eq!(pet.care_points, 0);
        Ok(())
    }

    #[test]
    fn refresh_fast_path_and_clock_skew_healing() -> Result<()> {
        let mut store = Store::open(Path::new(":memory:"))?;
        store.hatch("Mochi".into(), 5000)?;
        let fed = store.care(Action::Feed, 5000)?;
        assert!(fed.applied);

        // No tick due and no clock skew: fast path returns pet cleanly.
        let (pet, msg) = store.refresh(5100)?;
        assert!(msg.is_none());
        assert_eq!(pet.unwrap().last_action, 5000);

        // Clock steps backward to 3000: refresh heals last_action in SQLite.
        let (healed, msg) = store.refresh(3000)?;
        assert!(msg.is_none());
        assert_eq!(healed.unwrap().last_action, 2995);
        assert_eq!(Store::load(&store.connection)?.unwrap().last_action, 2995);
        Ok(())
    }
}
