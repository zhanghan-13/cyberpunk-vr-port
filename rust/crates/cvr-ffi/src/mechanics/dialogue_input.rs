//! Observe the active dialogue list on the game thread. No option is selected here.
use super::{boards, lobby_rtti as rt, menu_rt};
use cvr_input::dialogue::{self, Context};
use red4ext_abi::handle::Handle;

pub(super) fn reset() {
    dialogue::publish(Context::Idle, 0);
    dialogue::publish_crouch(false, 0);
}

fn context(player: &Handle, can_skip: bool) -> Option<Context> {
    let board = boards::ui_interactions_board(player).ok()?;
    if board.is_null() {
        return None;
    }
    let field = |name| boards::cached_field("UIInteractions", name).ok();
    let fallback = if can_skip {
        Context::Skip
    } else {
        Context::Idle
    };
    // Loot and ordinary interaction prompts are separate from DialogChoiceHubs.
    // Keep the Variant alive for all reads of its arrays and their fields.
    let value = rt::call(
        &board,
        "GetVariant",
        &[rt::A::P(field("DialogChoiceHubs")?.cast_const())],
    )?;
    let Some(list) = menu_rt::variant_inner(&value) else {
        return Some(fallback);
    };
    let hubs = list.f("choiceHubs")?;
    if hubs.len() == 0 {
        return Some(fallback);
    }
    let active = boards::get::<i32>(&board, "GetInt", field("ActiveChoiceHubID")?).ok()?;
    let rows = (0..hubs.len()).map(|i| {
        let hub = hubs.at(i)?;
        let id = hub.f("id")?.num()? as i32;
        let state = hub.f("activityState")?.num()? as i32;
        Some((id, state, hub.f("choices")?.len()))
    });
    dialogue::for_hubs(active, rows, fallback)
}

pub(super) fn update(player: &Handle, ready: bool, can_skip: bool) -> bool {
    let context = if ready && !player.is_null() {
        context(player, can_skip).unwrap_or_default()
    } else {
        Context::Idle
    };
    let now = cvr_body::teleport::now_ms();
    if context != dialogue::current(now) {
        cvr_host::vlog!("[comfort] dialogue input={context:?} native_hint={can_skip} time={now}\n");
    }
    dialogue::publish(context, now);
    matches!(context, Context::Choices(_))
}
