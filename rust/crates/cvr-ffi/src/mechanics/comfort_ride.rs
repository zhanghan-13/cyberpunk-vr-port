//! Check the live ride offer on the game thread. The generic visualizer
//! cannot target a particular hub. Only a fresh explicit request for an
//! unambiguous ride option may activate it. Never send an exit button.
use super::boards;
use super::lobby_rtti::{self as rt, Val, A};
use super::menu_rt::{cname, fbool, fid, ftext, variant_inner};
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

#[derive(Default, Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Offer {
    #[default]
    Absent,
    Manual,
    Dialog(usize, i32),
    Interaction(usize, i32),
}

impl Offer {
    pub(super) fn direct(self) -> bool {
        matches!(self, Self::Dialog(..) | Self::Interaction(..))
    }
}

fn classify(
    vehicle: usize,
    interaction: Option<(i32, bool, bool)>,
    dialogs: usize,
    ride: Option<(i32, bool)>,
    active: i32,
    index: i32,
) -> Offer {
    match (interaction, dialogs, ride) {
        (Some((id, true, true)), 0, None) if vehicle != 0 && id >= 0 => Offer::Interaction(vehicle, id),
        (None, 1, Some((id, true))) if vehicle != 0 && id >= 0 && id == active && index == 0 => Offer::Dialog(vehicle, id),
        (Some((_, true, _)), _, _) | (_, _, Some(_)) => Offer::Manual,
        _ => Offer::Absent,
    }
}

pub(super) fn observe(player: &Handle) -> Offer {
    inspect(player).unwrap_or_default()
}

fn inspect(player: &Handle) -> Option<Offer> {
    let vehicle = crate::player_camera_state::cvr_mounted_vehicle_identity();
    if vehicle == 0 || player.is_null() || boards::in_menu_cached(player).ok()?? {
        return None;
    }
    let board = boards::ui_interactions_board(player).ok()?;
    if board.is_null() {
        return None;
    }
    let field = |name| boards::cached_field("UIInteractions", name).ok();
    let read = |name| rt::call(&board, "GetVariant", &[A::P(field(name)?.cast_const())]);
    let int = |name| boards::get::<i32>(&board, "GetInt", field(name)?).ok();
    let interaction_value = read("InteractionChoiceHub")?;
    let mut interaction = None;
    if let Some(h) = variant_inner(&interaction_value) {
        if fbool(&h, "active") {
            let choices = h.f("choices")?;
            if choices.len() != 0 {
                let item = choices.at(0)?;
                let safe_action = choices.len() == 1
                    && fid(&item, "inputAction") == cname("Choice1")
                    && item.f("isHoldAction").is_some_and(|flag| !flag.bool());
                let id = h.f("id").and_then(|v| v.num()).map_or(-1, |n| n as i32);
                interaction = Some((id, offers_ride(&h), safe_action));
            }
        }
    }
    let value = read("DialogChoiceHubs")?;
    let mut count = 0;
    let mut ride = None;
    if let Some(list) = variant_inner(&value) {
        let hubs = list.f("choiceHubs")?;
        for i in 0..hubs.len() {
            let h = hubs.at(i)?;
            let state = h.f("activityState")?.num()? as i32;
            let choices = h.f("choices")?;
            if !matches!(state, 1..=3) || choices.len() == 0 {
                continue;
            }
            count += 1;
            if offers_ride(&h) {
                ride = Some((h.f("id")?.num()? as i32, state == 3 && choices.len() == 1));
            }
        }
    }
    Some(classify(
        vehicle,
        interaction,
        count,
        ride,
        int("ActiveChoiceHubID").unwrap_or(-1),
        int("SelectedIndex").unwrap_or(-1),
    ))
}

/// Re-read both hubs immediately before dispatch. No queued actions, cursor
/// movement, repeated presses, fallback to Exit, or advancing a quest fact.
pub(super) fn request(player: &Handle, shown: Offer) -> bool {
    if !shown.direct()
        || !cvr_engine::game_build::supported()
        || !crate::player_camera_state::passenger_seat(player)
        || super::game_paused() != Ok(false)
        || observe(player) != shown
    {
        return false;
    }
    let action = if matches!(shown, Offer::Dialog(..)) {
        "ChoiceApply"
    } else {
        "Choice1"
    };
    rt::global_call("VRInteractionAction", &[A::Name(cname(action))]).is_some_and(|o| Val::of(&o).bool())
}

#[cfg(test)]
mod tests {
    use super::{classify, ride_option, Offer};

    #[test]
    fn only_a_sole_confirmed_ride_offer_can_accept_a_manual_request() {
        let offer = Some((12, true));
        assert_eq!(classify(100, None, 1, offer, 12, 0), Offer::Dialog(100, 12));
        assert_eq!(classify(100, Some((5, true, true)), 0, None, -1, -1), Offer::Interaction(100, 5));
        assert_ne!(Offer::Interaction(100, 5), Offer::Interaction(100, 6));
        assert_ne!(Offer::Dialog(100, 12), Offer::Dialog(200, 12));
        for refused in [
            classify(100, Some((-1, true, true)), 0, None, 0, 0),
            classify(0, None, 1, offer, 12, 0),
            classify(100, None, 2, offer, 12, 0),
            classify(100, Some((5, false, false)), 1, offer, 12, 0),
            classify(100, None, 1, Some((12, false)), 12, 0),
            classify(100, None, 1, offer, 13, 0),
            classify(100, None, 1, offer, 12, 1),
            classify(100, Some((5, true, false)), 0, None, 12, 0),
            classify(100, Some((5, true, true)), 1, None, 12, 0),
            classify(100, None, 1, None, 12, 0),
        ] {
            assert!(!refused.direct());
        }
    }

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
