//! Read the passenger's current choices on the game thread. The game's Exit
//! action can dismount V, and VRInteractionAction cannot target a specific
//! hub and item. A ride prompt is only a hint for the player.
use super::boards;
use super::lobby_rtti::{self as rt, Val, A};
use super::menu_rt::{fbool, ftext, variant_inner};
use red4ext_abi::handle::Handle;

/// The four base-game 2.51 "Skip Ride" entries in the on-screen localization
/// table. The tutorial title, "Skip Travel" and "Skip Ahead" are different.
fn ride_option(label: &str, properties: u32) -> bool {
    const INACTIVE: u32 = 4; // gameinteractionsChoiceType
    properties & INACTIVE == 0
        && matches!(
            label.trim(),
            "LocKey#43536"
                | "LocKey#43537"
                | "LocKey#45501"
                | "LocKey#51076"
                | "Story-base-quest-side_quests-sq021-scenes-sq021_02_ride-_text"
                | "Story-base-quest-side_quests-sq021-scenes-sq021_02_ride-_text0"
                | "Story-base-quest-main_quests-epilogue-q204-scenes-q204_04_to_music_store-_text"
                | "Story-base-quest-main_quests-part1-q103-scenes-q103_07_ghost_town_drive-_text"
                | "跳过行驶阶段"
                | "跳過乘坐過程"
                | "Skip Ride"
        )
}

fn offers_ride(hub: &Val) -> bool {
    let Some(choices) = hub.f("choices") else { return false };
    (0..choices.len()).any(|i| {
        let Some(item) = choices.at(i) else { return false };
        let Some(flags) = item.f("type").and_then(|ty| ty.f("properties")).and_then(|p| p.num()) else {
            return false;
        };
        ride_option(&ftext(&item, "localizedName"), flags as u32)
    })
}

/// The caller checks that the player is a passenger. Keep each Variant alive
/// while borrowing its fields and never cache a choice across game updates.
pub(super) fn has_ride_prompt(player: &Handle) -> bool {
    if player.is_null() || boards::in_menu_cached(player).ok() != Some(Some(false)) {
        return false;
    }
    let Ok(defs) = boards::defs() else { return false };
    let Ok(def) = boards::definition(&defs, "UIInteractions") else {
        return false;
    };
    let Ok(board) = boards::system_board(def) else { return false };
    if board.is_null() {
        return false;
    }
    let read = |name: &str| {
        let field = boards::field(def, name).ok()?;
        rt::call(&board, "GetVariant", &[A::P(field.cast_const())])
    };
    if let Some(value) = read("InteractionChoiceHub") {
        if variant_inner(&value).is_some_and(|h| fbool(&h, "active") && offers_ride(&h)) {
            return true;
        }
    }
    let Some(value) = read("DialogChoiceHubs") else { return false };
    let Some(hubs) = variant_inner(&value).and_then(|v| v.f("choiceHubs")) else {
        return false;
    };
    (0..hubs.len()).any(|i| {
        let Some(hub) = hubs.at(i) else { return false };
        // EVisualizerActivityState: visible, available or active.
        let Some(state) = hub.f("activityState").and_then(|s| s.num()) else {
            return false;
        };
        matches!(state as i32, 1..=3) && offers_ride(&hub)
    })
}

#[cfg(test)]
mod tests {
    use super::ride_option;

    #[test]
    fn passenger_choices_recognize_only_the_ride_labels() {
        for label in [
            "LocKey#43536",
            "LocKey#43537",
            "LocKey#45501",
            "LocKey#51076",
            "Story-base-quest-side_quests-sq021-scenes-sq021_02_ride-_text0",
            "跳过行驶阶段",
            "跳過乘坐過程",
            "Skip Ride",
        ] {
            assert!(ride_option(label, 1));
            assert!(!ride_option(label, 1 | 4));
        }
    }

    #[test]
    fn other_skips_exit_and_dialogue_are_never_ride_prompts() {
        for label in [
            "",
            "Exit",
            "下车",
            "LocKey#53066",
            "LocKey#36196",
            "LocKey#36002",
            "LocKey#35482",
            "LocKey#78506",
            "LocKey#435360",
            "Skip",
            "Skip Travel",
            "Skip Ahead",
            "Skip Ride?",
            "跳过",
            "跳过行驶",
            "不跳过行驶阶段",
            "结束任务",
            "ChoiceApply",
        ] {
            assert!(!ride_option(label, 0), "{label}");
        }
    }
}
