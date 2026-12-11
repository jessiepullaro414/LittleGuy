//! XP, achievements, seasons, the wardrobe and its commands, persistence,
//! and the bundled item art against the bundled packs.

use std::path::{Path, PathBuf};

use littleguy_character::{
    discover, load_items, AnimationName, CharacterPack, Input, Item, Outfit, Slot,
};
use littleguy_rewards::{
    award, award_action, catch_up, celebration, equip, equipped, inventory, level_for, outfit,
    progress, quests, refresh_season, run_command, run_command_for, unequip, xp_for_level,
    ItemState, Reward, RewardEvent, XpReason, ACHIEVEMENTS, CATALOG, CHARACTER_SETTING,
    JOURNAL_DAILY_CAP, TASK_XP,
};
use littleguy_store::{Store, XpKind, GENERAL_WORKSPACE};
use littleguy_work::jiff::civil::{date, Date};
use littleguy_work::jiff::tz::{self, TimeZone};
use littleguy_work::jiff::Timestamp;
use littleguy_work::{Action, Ctx, Reply};

const WS: &str = GENERAL_WORKSPACE;

/// Noon UTC on a date.
fn at(d: Date) -> Timestamp {
    d.at(12, 0, 0, 0)
        .to_zoned_datetime(TimeZone::UTC)
        .unwrap()
        .timestamp()
}

fn ctx<'a>(tz: &'a TimeZone, now: Timestamp) -> Ctx<'a> {
    Ctx {
        workspace_id: WS,
        now,
        tz,
        export_dir: None,
    }
}

/// Runs a work command and awards every action it returns.
fn work(s: &Store, now: Timestamp, text: &str) -> (Reply, Vec<Reward>) {
    let tz = TimeZone::UTC;
    let c = ctx(&tz, now);
    let reply = littleguy_work::run_command(s, &c, text).expect("a work command");
    assert!(!reply.is_error, "{text}: {}", reply.markdown);
    let mut rewards = Vec::new();
    for a in &reply.actions {
        rewards.extend(award_action(s, WS, a, now, &tz).unwrap());
    }
    (reply, rewards)
}

fn mine(s: &Store, now: Timestamp, text: &str) -> Reply {
    let tz = TimeZone::UTC;
    run_command_for(s, &ctx(&tz, now), "walrus", text).expect("a rewards command")
}

/// The XP of the work itself, without the quests it happened to finish.
fn xp_of(r: &[Reward]) -> u32 {
    r.iter()
        .map(|r| match r {
            Reward::Xp {
                reason: XpReason::Quest { .. } | XpReason::Sweep,
                ..
            } => 0,
            Reward::Xp { amount, .. } => *amount,
            _ => 0,
        })
        .sum()
}

/// All XP but that of quests and achievements.
fn work_xp(s: &Store) -> u64 {
    use XpKind::{Achievement, Quest, Sweep};
    s.xp_tally(None)
        .unwrap()
        .iter()
        .filter(|t| ![Achievement, Quest, Sweep].contains(&t.kind))
        .map(|t| t.xp)
        .sum()
}

fn has_item(r: &[Reward], id: &str) -> bool {
    r.iter()
        .any(|r| matches!(r, Reward::ItemUnlocked { id: i, .. } if *i == id))
}

fn has_achievement(r: &[Reward], id: &str) -> bool {
    r.iter()
        .any(|r| matches!(r, Reward::Achievement { id: i, .. } if *i == id))
}

// A day outside every season.
const PLAIN: (i16, i8, i8) = (2026, 9, 3);

fn plain(offset: i64) -> Timestamp {
    let d = date(PLAIN.0, PLAIN.1, PLAIN.2);
    at(
        d.checked_add(littleguy_work::jiff::Span::new().days(offset))
            .unwrap(),
    )
}

#[test]
fn level_curve_is_gentle_and_monotonic() {
    assert_eq!(xp_for_level(1), 0);
    assert_eq!(xp_for_level(2), 50);
    assert_eq!(xp_for_level(3), 125);
    assert_eq!(xp_for_level(4), 225);
    assert_eq!(xp_for_level(5), 350);
    assert_eq!(level_for(0), 1);
    assert_eq!(level_for(49), 1);
    assert_eq!(level_for(50), 2);
    assert_eq!(level_for(124), 2);
    assert_eq!(level_for(125), 3);
    for l in 1..98 {
        assert!(xp_for_level(l + 1) > xp_for_level(l));
        assert_eq!(level_for(xp_for_level(l)), l);
    }
    assert_eq!(level_for(u64::MAX), 99);
}

#[test]
fn a_task_earns_xp_once_even_if_reopened() {
    let s = Store::open_in_memory().unwrap();
    let t = plain(0);
    work(&s, t, "/task Renew the cert");
    let (reply, r) = work(&s, t, "/done 1");
    assert!(matches!(&reply.actions[0], Action::TaskCompleted { .. }));
    assert_eq!(xp_of(&r), TASK_XP);
    assert!(has_achievement(&r, "first_task"));
    assert!(has_item(&r, "party_hat"));
    assert_eq!(
        celebration(&r).map(|i| matches!(i, Input::Celebrate { .. })),
        Some(true)
    );

    work(&s, t, "/reopen 1");
    let (_, r) = work(&s, t, "/done 1");
    assert!(r.is_empty(), "{r:?}");
    assert_eq!(work_xp(&s), u64::from(TASK_XP));
    assert_eq!(progress(&s).unwrap().tasks, 1);
}

#[test]
fn unverifiable_events_earn_nothing() {
    let s = Store::open_in_memory().unwrap();
    let tz = TimeZone::UTC;
    let t = plain(0);
    let e = RewardEvent::TaskCompleted { task_id: "nope" };
    assert!(award(&s, WS, &e, t, &tz).unwrap().is_empty());
    // An open (not done) task.
    work(&s, t, "/task Open one");
    let id = s.get_task_by_seq(WS, 1).unwrap().unwrap().id;
    let e = RewardEvent::TaskCompleted { task_id: &id };
    assert!(award(&s, WS, &e, t, &tz).unwrap().is_empty());
    // A done task looked up in another workspace.
    work(&s, t, "/done 1");
    s.create_workspace("other", "Other").unwrap();
    assert!(award(&s, "other", &e, t, &tz).unwrap().is_empty());
    let e = RewardEvent::JournalAdded { entry_id: "nope" };
    assert!(award(&s, WS, &e, t, &tz).unwrap().is_empty());
    assert_eq!(work_xp(&s), 10);
}

#[test]
fn journal_xp_is_capped_per_day() {
    let s = Store::open_in_memory().unwrap();
    let mut total = 0;
    for i in 0..JOURNAL_DAILY_CAP + 2 {
        let (_, r) = work(&s, plain(0), &format!("/journal note entry {i}"));
        total += xp_of(&r);
    }
    assert_eq!(total, 3 * JOURNAL_DAILY_CAP as u32);
    assert_eq!(progress(&s).unwrap().journal_entries, JOURNAL_DAILY_CAP + 2);
    // The next day earns again (plus a 2-day streak bonus).
    let (_, r) = work(&s, plain(1), "/journal note next day");
    assert!(r.iter().any(|r| matches!(
        r,
        Reward::Xp {
            amount: 3,
            reason: XpReason::Journal
        }
    )));
    assert!(r.iter().any(|r| matches!(
        r,
        Reward::Xp {
            amount: 4,
            reason: XpReason::Streak { days: 2 }
        }
    )));
}

#[test]
fn decisions_and_reports_unlock_their_items() {
    let s = Store::open_in_memory().unwrap();
    let (reply, r) = work(&s, plain(0), "/journal decision use retries with jitter");
    assert!(matches!(&reply.actions[0], Action::JournalAdded { .. }));
    assert!(has_achievement(&r, "first_journal"));
    assert!(has_achievement(&r, "first_decision"));
    assert!(has_item(&r, "round_glasses"));

    let (reply, r) = work(&s, plain(0), "/report week");
    assert_eq!(reply.actions, vec![Action::ReportDrafted]);
    assert_eq!(xp_of(&r), 5);
    assert!(has_achievement(&r, "first_report"));
    assert!(has_item(&r, "bow_tie"));
    // Once a day.
    let (_, r) = work(&s, plain(0), "/report week");
    assert!(r.is_empty());

    // Triage into the journal counts too.
    s.capture_inbox_at(WS, "found the root cause", "hotkey", 0)
        .unwrap();
    let (reply, _) = work(&s, plain(0), "/triage 1 journal finding");
    assert!(matches!(&reply.actions[0], Action::JournalAdded { .. }));
}

#[test]
fn streaks_give_a_gentle_bonus_and_achievements() {
    let s = Store::open_in_memory().unwrap();
    let mut bonuses = Vec::new();
    let mut all = Vec::new();
    for day in 0..6 {
        work(&s, plain(day), &format!("/task t{day}"));
        let (_, r) = work(&s, plain(day), &format!("/done {}", day + 1));
        bonuses.push(
            r.iter()
                .find_map(|r| match r {
                    Reward::Xp {
                        amount,
                        reason: XpReason::Streak { .. },
                    } => Some(*amount),
                    _ => None,
                })
                .unwrap_or(0),
        );
        all.extend(r);
    }
    assert_eq!(bonuses, vec![0, 4, 6, 8, 10, 10]);
    assert!(has_achievement(&all, "streak_3"));
    assert!(has_achievement(&all, "streak_5"));
    assert!(has_item(&all, "cozy_scarf"));
    let p = progress(&s).unwrap();
    assert_eq!(p.streak_days, 6);
    // A gap ends the streak without taking anything away.
    let xp = work_xp(&s);
    assert_eq!(p.streak_on(date(2026, 8, 17)), 0);
    work(&s, plain(9), "/task later");
    let (_, r) = work(&s, plain(9), "/done 7");
    assert_eq!(xp_of(&r), TASK_XP);
    assert_eq!(work_xp(&s), xp + u64::from(TASK_XP));
    assert_eq!(progress(&s).unwrap().streak_days, 1);
}

#[test]
fn level_up_dances_and_unlocks_level_items() {
    let s = Store::open_in_memory().unwrap();
    let mut level_ups = Vec::new();
    let mut all = Vec::new();
    for i in 1..=36 {
        work(&s, plain(0), &format!("/task t{i}"));
        let (_, r) = work(&s, plain(0), &format!("/done {i}"));
        if let Some(Input::Dance { event_id }) = celebration(&r) {
            level_ups.push(event_id);
        }
        all.extend(r);
    }
    // 360 XP is level 5 (and what those tasks earned on the side, more).
    let p = progress(&s).unwrap();
    assert!(p.level >= 5, "{p:?}");
    assert_eq!(p.level, level_for(p.xp));
    let n = level_ups.len();
    level_ups.sort_unstable();
    level_ups.dedup();
    assert_eq!(level_ups.len(), n, "a distinct event id per level");
    assert!(all.contains(&Reward::LevelUp { level: 2 }));
    assert!(has_item(&all, "beanie"));
    assert!(has_item(&all, "coffee_mug"));
    assert!(has_achievement(&all, "ten_tasks"));
    assert!(has_achievement(&all, "level_5"));
}

#[test]
fn seasonal_items_are_worn_in_season_and_kept_once_worn() {
    let s = Store::open_in_memory().unwrap();
    let utc = TimeZone::UTC;
    let dec = at(date(2026, 12, 9));
    let r = refresh_season(&s, dec, &utc).unwrap();
    for id in ["santa_hat", "hanukkah_scarf", "dreidel"] {
        assert!(has_item(&r, id), "{id}");
    }
    assert!(!has_item(&r, "witch_hat"));
    assert!(refresh_season(&s, dec, &utc).unwrap().is_empty(), "once");
    assert!(r.iter().all(|r| r.message().contains("In season")));

    let state = |now, id: &str| {
        inventory(&s, now, &utc)
            .unwrap()
            .into_iter()
            .find(|w| w.def.id == id)
            .unwrap()
            .state
    };
    assert_eq!(state(dec, "hanukkah_scarf"), ItemState::InSeason);
    assert_eq!(state(dec, "witch_hat"), ItemState::Locked);

    // Worn in season: kept for good, and two achievements.
    let r = equip(&s, "walrus", "hanukkah_scarf", dec, &utc).unwrap();
    assert!(has_achievement(&r, "dressed_up"));
    assert!(has_achievement(&r, "in_season"));
    let feb = at(date(2027, 2, 1));
    assert_eq!(state(feb, "hanukkah_scarf"), ItemState::Owned);
    assert_eq!(state(feb, "dreidel"), ItemState::OutOfSeason);
    assert_eq!(state(feb, "santa_hat"), ItemState::OutOfSeason);
    let e = equip(&s, "walrus", "dreidel", feb, &utc).unwrap_err();
    assert!(e.message().contains("only in season"), "{}", e.message());
    equip(&s, "penguin", "hanukkah_scarf", feb, &utc).unwrap();
    // Back next season, and wearable again then.
    let next = at(date(2027, 12, 20));
    assert_eq!(state(next, "dreidel"), ItemState::InSeason);
    equip(&s, "walrus", "dreidel", next, &utc).unwrap();

    // A seasonal item can be worn in season even before any refresh.
    let s2 = Store::open_in_memory().unwrap();
    equip(&s2, "fiona", "witch_hat", at(date(2026, 10, 31)), &utc).unwrap();
    assert_eq!(equipped(&s2, "fiona").unwrap()[0].def.id, "witch_hat");
}

#[test]
fn seasons_follow_the_users_time_zone() {
    let s = Store::open_in_memory().unwrap();
    // 03:00 UTC on 1 December is still 30 November at UTC-5.
    let t = date(2026, 12, 1)
        .at(3, 0, 0, 0)
        .to_zoned_datetime(TimeZone::UTC)
        .unwrap()
        .timestamp();
    let west = TimeZone::fixed(tz::offset(-5));
    assert!(refresh_season(&s, t, &west).unwrap().is_empty());
    assert!(!refresh_season(&s, t, &TimeZone::UTC).unwrap().is_empty());
}

#[test]
fn award_also_grants_season_items() {
    let s = Store::open_in_memory().unwrap();
    work(&s, at(date(2026, 4, 2)), "/task Plant tomatoes");
    let (_, r) = work(&s, at(date(2026, 4, 2)), "/done 1");
    assert!(has_item(&r, "flower_crown"));
}

#[test]
fn equipped_items_are_per_character_and_locked_items_refused() {
    let s = Store::open_in_memory().unwrap();
    let utc = TimeZone::UTC;
    let t = plain(0);
    let e = equip(&s, "walrus", "party_hat", t, &utc).unwrap_err();
    assert!(e.message().contains("still locked"), "{}", e.message());
    assert!(equip(&s, "walrus", "jetpack", t, &utc).is_err());
    work(&s, t, "/task a");
    work(&s, t, "/done 1");
    work(&s, t, "/journal decision ship it");
    equip(&s, "walrus", "party_hat", t, &utc).unwrap();
    equip(&s, "walrus", "round_glasses", t, &utc).unwrap();
    equip(&s, "kerrigan", "round_glasses", t, &utc).unwrap();
    let w: Vec<_> = equipped(&s, "walrus")
        .unwrap()
        .iter()
        .map(|e| (e.slot, e.def.id))
        .collect();
    assert_eq!(
        w,
        vec![(Slot::Head, "party_hat"), (Slot::Face, "round_glasses")]
    );
    assert_eq!(equipped(&s, "kerrigan").unwrap().len(), 1);
    assert!(equipped(&s, "penguin").unwrap().is_empty());
    assert_eq!(
        unequip(&s, "walrus", Slot::Head).unwrap().map(|d| d.id),
        Some("party_hat")
    );
    assert_eq!(unequip(&s, "walrus", Slot::Head).unwrap(), None);
    assert_eq!(equipped(&s, "kerrigan").unwrap().len(), 1);
}

#[test]
fn progress_survives_restarts_and_character_switches() {
    let dir = std::env::temp_dir().join(format!("lg-rewards-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("littleguy.db");
    let utc = TimeZone::UTC;
    let t = plain(0);
    let xp = {
        let s = Store::open(&path).unwrap();
        s.set_setting(CHARACTER_SETTING, "walrus").unwrap();
        work(&s, t, "/task a");
        work(&s, t, "/done 1");
        equip(&s, "walrus", "party_hat", t, &utc).unwrap();
        // Switch character: progress is the same, the outfit is per character.
        s.set_setting(CHARACTER_SETTING, "kerrigan").unwrap();
        let r = run_command(&s, &ctx(&utc, t), "/wear party hat").unwrap();
        assert!(r.markdown.contains("Kerrigan is wearing"), "{}", r.markdown);
        assert_eq!(
            r.actions,
            vec![Action::WardrobeChanged {
                character_id: "kerrigan".into()
            }]
        );
        run_command(&s, &ctx(&utc, t), "/unwear hat").unwrap();
        s.total_xp().unwrap()
    };
    let s = Store::open(&path).unwrap();
    let p = progress(&s).unwrap();
    assert_eq!((p.xp, p.tasks, work_xp(&s)), (xp, 1, 10));
    assert_eq!(equipped(&s, "walrus").unwrap()[0].def.id, "party_hat");
    assert!(equipped(&s, "kerrigan").unwrap().is_empty());
    assert_eq!(s.achievements().unwrap().len(), 2); // first_task, dressed_up
                                                    // Repeating the same completion after the restart still earns nothing.
    let id = s.get_task_by_seq(WS, 1).unwrap().unwrap().id;
    let e = RewardEvent::TaskCompleted { task_id: &id };
    assert!(award(&s, WS, &e, t, &utc).unwrap().is_empty());
    drop(s);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn commands_reply_and_ignore_other_text() {
    let s = Store::open_in_memory().unwrap();
    let utc = TimeZone::UTC;
    let t = at(date(2026, 12, 9));
    let c = ctx(&utc, t);
    for other in ["hello", "/today", "/wearable", "/tasks", "xp", "/ xp"] {
        assert!(run_command(&s, &c, other).is_none(), "{other}");
    }
    let m = mine(&s, t, "/xp").markdown;
    assert!(m.contains("**Level 1: Intern** · 0 XP"), "{m}");
    assert!(m.contains("0 / 50 XP to level 2"), "{m}");
    assert!(m.contains("Next unlock: Cowboy hat at level 2"), "{m}");
    assert_eq!(mine(&s, t, "/level").markdown, m);

    let m = mine(&s, t, "/wardrobe").markdown;
    assert!(m.contains("Walrus is wearing nothing"), "{m}");
    assert!(m.contains("Hanukkah scarf (in season"), "{m}");
    assert!(m.contains("Party hat (complete a task"), "{m}");

    let r = mine(&s, t, "/wear");
    assert!(r.is_error);
    let r = mine(&s, t, "/wear <b>robe</b>");
    assert!(r.is_error && !r.markdown.contains("<b>"), "{}", r.markdown);
    let r = mine(&s, t, "/wear party hat");
    assert!(
        r.is_error && r.markdown.contains("still locked"),
        "{}",
        r.markdown
    );
    let r = mine(&s, t, "/wear Hanukkah scarf");
    assert!(!r.is_error, "{}", r.markdown);
    assert!(
        r.markdown
            .contains("Walrus is wearing the **Hanukkah scarf**"),
        "{}",
        r.markdown
    );
    assert!(
        r.markdown.contains("Achievement: Dressed up"),
        "{}",
        r.markdown
    );
    assert_eq!(
        r.actions,
        vec![Action::WardrobeChanged {
            character_id: "walrus".into()
        }]
    );
    let m = mine(&s, t, "/wardrobe").markdown;
    assert!(m.contains("**Hanukkah scarf** (wearing)"), "{m}");

    let r = mine(&s, t, "/unwear sideways");
    assert!(r.is_error);
    let r = mine(&s, t, "/unwear hanukkah scarf");
    assert!(r.markdown.contains("Took off the **Hanukkah scarf**"));
    assert_eq!(r.actions.len(), 1);
    let r = mine(&s, t, "/unwear neck");
    assert!(r.markdown.contains("isn't wearing anything"));
    assert!(r.actions.is_empty());

    let m = mine(&s, t, "/achievements").markdown;
    let all = ACHIEVEMENTS.len();
    assert!(m.contains(&format!("(2 of {all})")), "{m}");
    assert!(m.contains("**Style** 2 of 6: Dressed up, In season"), "{m}");
    assert!(m.contains("- First task: complete a task\n"), "{m}");
    let m = mine(&s, t, "/achievements style").markdown;
    assert!(
        m.contains("- **Dressed up** (bronze)") && !m.contains("First task"),
        "{m}"
    );
    assert!(m.contains("own 25 wardrobe items ("), "{m}");
    // The secret ones stay secret.
    let m = mine(&s, t, "/achievements all").markdown;
    assert!(m.contains("- ??? (bronze)") && !m.contains("Friday"), "{m}");
    let r = mine(&s, t, "/achievements <b>");
    assert!(r.is_error && !r.markdown.contains("<b>"));
    let m = mine(&s, t, "/quests").markdown;
    assert_eq!(m.matches("\n- ").count(), 3, "{m}");
}

// ---------------------------------------------------------------------------
// The bundled art
// ---------------------------------------------------------------------------

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn bundled_items() -> Vec<Item> {
    load_items(&repo().join("packs/items"))
        .into_iter()
        .map(|(p, r)| r.unwrap_or_else(|e| panic!("{}: {e}", p.display())))
        .collect()
}

fn bundled_packs() -> Vec<CharacterPack> {
    discover(&repo().join("packs"))
        .into_iter()
        .map(|(p, r)| r.unwrap_or_else(|e| panic!("{}: {e}", p.display())))
        .collect()
}

#[test]
fn every_catalog_item_has_matching_art() {
    let items = bundled_items();
    assert_eq!(items.len(), CATALOG.len());
    for def in CATALOG {
        let art = items
            .iter()
            .find(|i| i.id == def.id)
            .unwrap_or_else(|| panic!("no art for {}", def.id));
        assert_eq!(art.slot, def.slot, "{}", def.id);
        assert_eq!(art.name, def.name, "{}", def.id);
    }
}

#[test]
fn the_eight_packs_still_load_and_wear_every_item_on_every_frame() {
    let packs = bundled_packs();
    let ids: Vec<&str> = packs.iter().map(|p| p.id()).collect();
    assert_eq!(
        ids,
        ["cruiser", "fiona", "franklin", "kerrigan", "kirby", "penguin", "rob", "walrus"]
    );
    let items = bundled_items();
    let (mut buf, mut bare) = (Vec::new(), Vec::new());
    for pack in &packs {
        let (fw, fh) = pack.frame_size();
        for item in &items {
            let o = Outfit::new(pack.id(), &[item]);
            let m = o.margins(pack);
            // Most things stay near the frame; what is on the back (wings,
            // a balloon) reaches further out.
            let (up, out) = if item.slot == Slot::Back {
                (20, 12)
            } else {
                (14, 4)
            };
            assert!(
                m.top <= up && m.left <= out && m.right <= out && m.bottom <= 5,
                "{} on {}: {m:?}",
                item.id,
                pack.id()
            );
            for name in AnimationName::ALL {
                let anim = pack.animation(name);
                for i in 0..anim.frames.len() {
                    o.compose_into(anim, i, &mut buf);
                    assert_eq!(buf.len(), (fw * fh * 4) as usize);
                    Outfit::empty().compose_padded_into(anim, i, m, &mut bare);
                    o.compose_padded_into(anim, i, m, &mut buf);
                    // The item really is drawn: the frame changed somewhere.
                    if anim.anchors.contains_key(&item.anchor) {
                        assert_ne!(buf, bare, "{} on {} {name} {i}", item.id, pack.id());
                    }
                    assert_eq!(
                        buf.len(),
                        ((fw + m.left + m.right) * (fh + m.top + m.bottom) * 4) as usize
                    );
                }
            }
        }
    }
}

#[test]
fn outfit_comes_from_what_the_character_wears() {
    let s = Store::open_in_memory().unwrap();
    let utc = TimeZone::UTC;
    let t = at(date(2026, 12, 9));
    let items = bundled_items();
    assert!(outfit(&s, "walrus", &items).unwrap().is_empty());
    equip(&s, "walrus", "santa_hat", t, &utc).unwrap();
    equip(&s, "walrus", "dreidel", t, &utc).unwrap();
    let o = outfit(&s, "walrus", &items).unwrap();
    assert!(!o.is_empty());
    assert!(outfit(&s, "penguin", &items).unwrap().is_empty());
    // Worn items with no loaded art are skipped.
    assert!(outfit(&s, "walrus", &[]).unwrap().is_empty());
}

#[test]
fn treats_are_counted_per_character_and_celebrated_without_xp() {
    let s = Store::open_in_memory().unwrap();
    let now = at(date(2026, 12, 10));
    let before = littleguy_rewards::progress(&s).unwrap().xp;
    let r = mine(&s, now, "/treat");
    assert!(!r.is_error, "{}", r.markdown);
    assert!(
        r.markdown.starts_with("*Walrus ") && r.markdown.contains("the treat.*"),
        "{}",
        r.markdown
    );
    assert!(r.markdown.contains("The first treat!"), "{}", r.markdown);
    assert_eq!(
        r.actions,
        [Action::Treat {
            character_id: "walrus".into(),
            count: 1
        }]
    );
    let r = mine(&s, now, "/treat biscuit");
    assert!(r.markdown.contains(" the biscuit.*"), "{}", r.markdown);
    assert!(r.markdown.contains("treat number 2"), "{}", r.markdown);
    let r = mine(&s, now, "/treat   a   warm *herring*");
    assert!(
        r.markdown.contains(r" a warm \*herring\*.*"),
        "{}",
        r.markdown
    );
    // Each character keeps its own count.
    let tz = TimeZone::UTC;
    let k = run_command_for(&s, &ctx(&tz, now), "kirby", "/treat").unwrap();
    assert!(k.markdown.starts_with("*Kirby "), "{}", k.markdown);
    assert!(k.markdown.contains("The first treat!"), "{}", k.markdown);
    // Treats are free to give, so they earn no XP.
    for a in &k.actions {
        assert!(award_action(&s, WS, a, now, &tz).unwrap().is_empty());
    }
    assert_eq!(littleguy_rewards::progress(&s).unwrap().xp, before);
    // A long treat name is cut short.
    let r = mine(&s, now, &format!("/treat {}", "x".repeat(200)));
    assert!(r.markdown.chars().count() < 120, "{}", r.markdown);
}

#[test]
fn every_bundled_pack_says_thanks_for_a_treat() {
    for pack in bundled_packs() {
        let line = pack.manifest().personality.get("treat");
        assert!(
            line.is_some_and(|l| !l.trim().is_empty()),
            "{} has no treat line",
            pack.id()
        );
    }
}

#[test]
fn what_was_earned_before_an_item_was_added_unlocks_it() {
    let s = Store::open_in_memory().unwrap();
    let utc = TimeZone::UTC;
    let t = plain(0);
    let id = |r: &Reward| match r {
        Reward::ItemUnlocked { id, .. } => Some(*id),
        _ => None,
    };
    let first: Vec<_> = catch_up(&s, t, &utc)
        .unwrap()
        .iter()
        .filter_map(id)
        .collect();
    assert_eq!(
        first,
        ["propeller_cap", "bandana", "rubber_duck", "balloon"],
        "everyone's from the start"
    );
    assert!(catch_up(&s, t, &utc).unwrap().is_empty(), "once");
    equip(&s, "walrus", "balloon", t, &utc).unwrap();
    // An achievement and a level reached before their items existed.
    s.unlock_achievement("ten_tasks", 1).unwrap();
    s.record_xp("x", littleguy_store::XpKind::Task, 60, "2026-07-01", 1)
        .unwrap();
    let more: Vec<_> = catch_up(&s, t, &utc)
        .unwrap()
        .iter()
        .filter_map(id)
        .collect();
    assert!(more.contains(&"cowboy_hat"), "{more:?}");
    assert!(more.contains(&"top_hat"), "{more:?}");
    assert!(!more.contains(&"crown"), "{more:?}");
    // The achievement's XP is given late, once.
    let xp = s.total_xp().unwrap();
    assert!(xp >= 60 + 25, "{xp}");
    assert!(catch_up(&s, t, &utc).unwrap().is_empty());
    assert_eq!(s.total_xp().unwrap(), xp);
    // And alone it doesn't make today an active day.
    assert_eq!(
        progress(&s).unwrap().last_active_day,
        Some(date(2026, 7, 1))
    );
}

/// Sends a message and returns what it earned.
fn say(s: &Store, now: Timestamp, key: &str, text: &str) -> Vec<Reward> {
    let e = RewardEvent::Message { key, text };
    award(s, WS, &e, now, &TimeZone::UTC).unwrap()
}

/// A key that is, or isn't, a lucky one.
fn message_key(n: u64, lucky: bool) -> String {
    (0..)
        .map(|i| format!("{n}-{i}"))
        .find(|k| littleguy_rewards::is_lucky(k) == lucky)
        .unwrap()
}

#[test]
fn every_message_earns_something() {
    let s = Store::open_in_memory().unwrap();
    let t = plain(0);
    let key = |n| message_key(n, false);
    let msg = |r: &[Reward]| {
        r.iter().find_map(|r| match r {
            Reward::Xp {
                amount,
                reason: XpReason::Message | XpReason::Lucky,
            } => Some(*amount),
            _ => None,
        })
    };
    let r = say(&s, t, &key(0), "hi");
    assert_eq!(msg(&r), Some(1));
    assert!(has_achievement(&r, "first_message"));
    assert!(r.iter().any(|r| matches!(
        r,
        Reward::Xp {
            reason: XpReason::Hello,
            amount: 5
        }
    )));
    // The same message twice is still one message.
    assert!(say(&s, t, &key(0), "hi").is_empty());
    let r = say(&s, t, &key(1), "/xp");
    assert_eq!(msg(&r), Some(1));
    assert!(r.iter().all(|r| !matches!(
        r,
        Reward::Xp {
            reason: XpReason::Hello,
            ..
        }
    )));
    assert!(r[0].is_quiet());
    for (n, text, want) in [
        (2, "x".repeat(199), 1),
        (3, "x".repeat(200), 2),
        (4, "x".repeat(600), 3),
        (5, format!("OPS-12 {}", "x".repeat(600)), 4),
        (6, format!("/ask {}", "x".repeat(600)), 1),
    ] {
        assert_eq!(msg(&say(&s, t, &key(n), &text)), Some(want), "{n}");
    }
    let r = say(&s, t, &message_key(7, true), "hi");
    assert_eq!(msg(&r), Some(6));
    assert!(has_achievement(&r, "lucky") && !r[0].is_quiet());
    // The ninth is ordinary; the tenth is a combo.
    let combo = |r: &[Reward]| {
        r.iter().any(|r| {
            matches!(
                r,
                Reward::Xp {
                    reason: XpReason::Combo { messages: 10 },
                    amount: 5
                }
            )
        })
    };
    assert!(!combo(&say(&s, t, &key(8), "hi")));
    assert!(combo(&say(&s, t, &key(9), "hi")));
    assert_eq!(s.count_xp_events(XpKind::Message).unwrap(), 10);
}

#[test]
fn jira_and_github_work_earns_xp_up_to_a_point() {
    let s = Store::open_in_memory().unwrap();
    let t = plain(0);
    let tz = TimeZone::UTC;
    let call = |id: &str, tool: &str, class: &str| {
        let e = RewardEvent::ToolCall {
            id,
            tool,
            class,
            args: "{}",
        };
        award(&s, WS, &e, t, &tz).unwrap()
    };
    let r = call("1", "create_pull_request", "write");
    assert_eq!(xp_of(&r), 20);
    assert!(has_achievement(&r, "first_pr"));
    assert!(call("1", "create_pull_request", "write").is_empty(), "once");
    assert_eq!(xp_of(&call("2", "transitionJiraIssue", "write")), 5);
    assert!(call("3", "delete_repository", "destructive").is_empty());
    let r = call("4", "pull_request_review_write", "write");
    assert!(!has_achievement(&r, "full_circle"));
    let r = call("5", "merge_pull_request", "write");
    assert!(has_achievement(&r, "full_circle"));
    // Looking things up can't be farmed, but still counts.
    let xp: u32 = (0..40)
        .map(|i| xp_of(&call(&format!("look{i}"), "get_issue", "read")))
        .sum();
    assert_eq!(xp, 25);
    assert_eq!(s.count_xp_events(XpKind::Lookup).unwrap(), 40);
    assert!(s
        .achievements()
        .unwrap()
        .iter()
        .any(|a| a.0 == "lookups_25"));
    // Thursday.
    assert!(!has_achievement(&r, "friday_merge"));
    let e = RewardEvent::ToolCall {
        id: "6",
        tool: "merge_pull_request",
        class: "write",
        args: "{}",
    };
    let r = award(&s, WS, &e, plain(1), &tz).unwrap();
    assert!(has_achievement(&r, "friday_merge"));
}

#[test]
fn commits_and_focus_earn_xp() {
    let s = Store::open_in_memory().unwrap();
    let tz = TimeZone::UTC;
    let ids: Vec<String> = (0..12).map(|i| format!("c{i}")).collect();
    let commits = |ids: &[String], day| {
        award(&s, WS, &RewardEvent::Commits { ids }, plain(day), &tz).unwrap()
    };
    let r = commits(&ids[..2], 0);
    assert_eq!(r[0].message(), "+10 XP for 2 commits");
    assert!(commits(&ids[..2], 0).is_empty(), "each once");
    assert_eq!(xp_of(&commits(&ids, 0)), 40, "ten a day");
    assert!(commits(&ids, 1).is_empty());
    assert!(commits(&[], 1).is_empty());
    let focus = |key, minutes| {
        let e = RewardEvent::Focus { key, minutes };
        xp_of(&award(&s, WS, &e, plain(0), &tz).unwrap())
    };
    assert_eq!(focus("a", 25), 5);
    assert_eq!(focus("a", 25), 0);
    assert_eq!(focus("b", 1), 1);
    assert_eq!(focus("c", 480), 12);
}

#[test]
fn weekends_dont_break_a_streak() {
    let s = Store::open_in_memory().unwrap();
    let day = |d: &str| {
        s.record_xp(d, XpKind::Task, 1, d, 1).unwrap();
        progress(&s).unwrap()
    };
    // Thursday, Friday, Monday.
    day("2026-09-03");
    let p = day("2026-09-04");
    assert_eq!(p.streak_days, 2);
    for d in [4, 5, 6, 7] {
        assert_eq!(p.streak_on(date(2026, 9, d)), 2, "{d}");
    }
    assert_eq!(p.streak_on(date(2026, 9, 8)), 0);
    assert_eq!(day("2026-09-07").streak_days, 3);
    // Worked a Saturday; that still leads to Monday.
    day("2026-09-08");
    day("2026-09-09");
    day("2026-09-10");
    day("2026-09-11");
    assert_eq!(day("2026-09-12").streak_days, 8);
    assert_eq!(day("2026-09-14").streak_days, 9);
    // Tuesday missed.
    assert_eq!(day("2026-09-16").streak_days, 1);
}

#[test]
fn quests_pay_once_and_a_sweep_pays_more() {
    let s = Store::open_in_memory().unwrap();
    let today = plain(0);
    let d = date(PLAIN.0, PLAIN.1, PLAIN.2);
    let want = quests(&s, d).unwrap();
    let mut all = Vec::new();
    for (n, q) in want.iter().enumerate() {
        // All but the last step behind the app's back, then a real event.
        for i in 0..q.def.need.saturating_sub(1) {
            let k = format!("x{n}-{i}");
            s.record_xp(&k, q.def.kind, 0, &d.to_string(), 1).unwrap();
        }
        let k = format!("last{n}");
        s.record_xp(&k, q.def.kind, 0, &d.to_string(), 1).unwrap();
        all.extend(say(&s, today, &message_key(n as u64, false), "hi"));
    }
    let done = all
        .iter()
        .filter(|r| {
            matches!(
                r,
                Reward::Xp {
                    reason: XpReason::Quest { .. },
                    amount: 15
                }
            )
        })
        .count();
    assert_eq!(done, 3, "{all:?}");
    assert!(all.iter().any(|r| matches!(
        r,
        Reward::Xp {
            reason: XpReason::Sweep,
            amount: 25
        }
    )));
    assert!(has_achievement(&all, "first_sweep"));
    let again = say(&s, today, &message_key(99, false), "hi");
    assert!(again.iter().all(|r| !matches!(
        r,
        Reward::Xp {
            reason: XpReason::Sweep,
            ..
        }
    )));
    assert!(
        mine(&s, today, "/quests")
            .markdown
            .matches("**Done:**")
            .count()
            == 3
    );
}

#[test]
fn outfits_are_saved_worn_and_forgotten() {
    let s = Store::open_in_memory().unwrap();
    let t = plain(0);
    let utc = TimeZone::UTC;
    catch_up(&s, t, &utc).unwrap();
    assert!(mine(&s, t, "/outfit").markdown.contains("No outfits saved"));
    assert!(mine(&s, t, "/outfit save party").is_error, "nothing worn");
    mine(&s, t, "/wear propeller cap");
    mine(&s, t, "/wear balloon");
    assert!(!mine(&s, t, "/outfit save  Party  Time").is_error);
    for bad in ["/outfit save", "/outfit save <b>", "/outfit save list"] {
        assert!(mine(&s, t, bad).is_error, "{bad}");
    }
    mine(&s, t, "/unwear head");
    mine(&s, t, "/wear bandana");
    let r = mine(&s, t, "/outfit PARTY time");
    assert!(
        r.markdown.contains("Propeller cap, Balloon"),
        "{}",
        r.markdown
    );
    assert_eq!(r.actions.len(), 1);
    let worn: Vec<_> = equipped(&s, "walrus")
        .unwrap()
        .iter()
        .map(|e| e.def.id)
        .collect();
    assert_eq!(worn, ["propeller_cap", "balloon"], "and nothing else");
    // Another character can wear it too.
    let tz = TimeZone::UTC;
    let k = run_command_for(&s, &ctx(&tz, t), "kirby", "/outfit party time").unwrap();
    assert!(!k.is_error, "{}", k.markdown);
    let l = mine(&s, t, "/outfits");
    assert!(l.markdown.contains("**party time**"), "{}", l.markdown);
    assert_eq!(l.buttons[0].command, "/outfit party time");
    assert!(!mine(&s, t, "/outfit delete party time").is_error);
    assert!(mine(&s, t, "/outfit delete party time").is_error);
    assert!(mine(&s, t, "/outfit party time").is_error);
    // What is out of season is left off.
    let d = littleguy_rewards::dress(
        &s,
        "walrus",
        &[
            littleguy_rewards::item("elf_hat").unwrap(),
            littleguy_rewards::item("bandana").unwrap(),
        ],
        t,
        &utc,
    )
    .unwrap();
    assert_eq!((d.on.len(), d.missing[0].id), (1, "elf_hat"));
}

#[test]
fn a_surprise_wears_only_what_can_be_worn() {
    let s = Store::open_in_memory().unwrap();
    let t = plain(0);
    let utc = TimeZone::UTC;
    assert!(mine(&s, t, "/surprise").is_error, "nothing to wear yet");
    catch_up(&s, t, &utc).unwrap();
    let mut seen = std::collections::BTreeSet::new();
    for seed in 0..40 {
        let d = littleguy_rewards::surprise(&s, "walrus", seed, t, &utc).unwrap();
        assert!(!d.on.is_empty() && d.missing.is_empty());
        seen.extend(d.on.iter().map(|i| i.id));
    }
    assert!(seen.len() >= 4, "{seen:?}");
    assert!(!mine(&s, t, "/surprise").is_error);
}

#[test]
fn there_is_something_to_wear_in_every_spot_and_it_can_be_worn() {
    let s = Store::open_in_memory().unwrap();
    let tz = TimeZone::UTC;
    let t = plain(0);
    for def in CATALOG {
        s.unlock_item(def.id, "level", 1).unwrap();
        s.keep_item(def.id, 1).unwrap();
        equip(&s, "walrus", def.id, t, &tz).unwrap_or_else(|e| panic!("{}: {e}", def.id));
    }
    let worn = equipped(&s, "walrus").unwrap();
    let slots: Vec<Slot> = worn.iter().map(|e| e.slot).collect();
    for slot in Slot::ALL {
        assert!(slots.contains(&slot), "nothing for {slot}");
    }
}

fn cheat(s: &Store, code: &str, t: Timestamp) -> littleguy_rewards::Cheated {
    let c = littleguy_rewards::find_cheat(code).unwrap();
    littleguy_rewards::use_cheat(s, c, t, &TimeZone::UTC).unwrap()
}

#[test]
fn a_secret_item_shows_up_only_with_its_code() {
    let s = Store::open_in_memory().unwrap();
    let (tz, t) = (TimeZone::UTC, plain(0));
    let seen = |s: &Store| {
        let all = inventory(s, t, &tz).unwrap();
        all.iter().filter(|w| w.def.id == "pixel_crown").count()
    };
    assert_eq!(seen(&s), 0);
    assert!(equip(&s, "walrus", "pixel_crown", t, &tz).is_err());
    let got = cheat(&s, "insert coin", t);
    assert_eq!(got.items, 1);
    assert!(matches!(
        got.rewards[..],
        [Reward::ItemUnlocked {
            id: "pixel_crown",
            ..
        }]
    ));
    assert_eq!(seen(&s), 1);
    equip(&s, "walrus", "pixel_crown", t, &tz).unwrap();
    // Once.
    assert_eq!(cheat(&s, "insert coin", t), Default::default());
}

#[test]
fn the_code_for_everything_opens_the_wardrobe_and_gives_no_xp() {
    let s = Store::open_in_memory().unwrap();
    let (tz, t) = (TimeZone::UTC, plain(0));
    let got = cheat(&s, "OPENSESAME", t);
    assert_eq!((got.rewards.len(), got.items), (0, CATALOG.len()));
    assert_eq!(s.total_xp().unwrap(), 0);
    let all = inventory(&s, t, &tz).unwrap();
    assert_eq!(all.len(), CATALOG.len());
    assert!(all.iter().all(|w| w.state == ItemState::Owned));
    // Having them isn't earning them: no collector's achievements...
    littleguy_rewards::catch_up(&s, t, &tz).unwrap();
    let earned = s.achievements().unwrap();
    assert!(earned.is_empty(), "{earned:?}");
    // ...and earning one later still is.
    assert!(s.unlock_item("beanie", "level", 5).unwrap());
    assert!(!s.unlock_item("beanie", "level", 6).unwrap());
    assert_eq!(cheat(&s, "OPENSESAME", t).items, 0);
}

#[test]
fn xp_codes_work_every_time_and_are_not_a_day_of_work() {
    let s = Store::open_in_memory().unwrap();
    let t = plain(0);
    assert_eq!(
        cheat(&s, "rosebud", t).rewards[0],
        Reward::Xp {
            amount: 50,
            reason: XpReason::Cheat
        }
    );
    let later = t + littleguy_work::jiff::SignedDuration::from_secs(1);
    cheat(&s, "rosebud", later);
    let cheated = |s: &Store| {
        let all = s.xp_tally(None).unwrap();
        all.iter()
            .find(|t| t.kind == littleguy_store::XpKind::Cheat)
            .map_or(0, |t| t.xp)
    };
    assert_eq!(cheated(&s), 100);
    assert!(s.xp_days(10).unwrap().is_empty());
    // To the next level, whatever is missing.
    let before = progress(&s).unwrap().level;
    let got = cheat(&s, "levelup", later);
    let now = progress(&s).unwrap().level;
    assert!(now > before, "{before} to {now}");
    assert!(got.rewards.contains(&Reward::LevelUp { level: now }));
}
