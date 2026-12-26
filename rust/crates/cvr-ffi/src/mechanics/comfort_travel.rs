//! Optional travel to an unlocked dataterm near a custom waypoint. The pin is
//! used for ranking only. The game's fast travel system owns the actual move.
use super::belt::{cn, h, m};
use super::lobby_rtti as rt;
use super::{boards, game_system, lobby_ink, menu_main, menu_rt};
use crate::script_call::{type_info, Value};
use red4ext_abi::{cname::CName, handle::Handle};

const MAX_DISTANCE_M: f32 = 500.0;
const UNAVAILABLE: &str = "Fast travel is unavailable";
const ON_FOOT: &str = "Exit the vehicle and stand on the ground";
const NO_PIN: &str = "Set a custom waypoint on the world map";
const NO_STATION: &str = "No unlocked fast travel point near the waypoint";

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Destination {
    pub name: String,
    pub distance: f32,
    player: u64,
    pin: Marker,
    station: Marker,
    record: u64,
    node: u64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Marker {
    id: u64,
    pos: [f32; 3],
}

fn marker(pin: &Handle) -> Option<Marker> {
    let id = m::<u64>(pin, "GetNewMappinID", &[]).ok()?;
    let [x, y, z, _] = m::<[f32; 4]>(pin, "GetWorldPosition", &[]).ok()?;
    let pos = [x, y, z];
    (id != 0 && pos != [0.0; 3] && pos.iter().all(|v| v.is_finite())).then_some(Marker { id, pos })
}

fn waypoint(system: &Handle) -> Option<Marker> {
    // gameNewMappinID is a single Uint64. Never round it through a floating point UI value.
    let id = m::<u64>(system, "GetManuallyTrackedMappinID", &[]).ok()?;
    if id == 0 {
        return None;
    }
    let pin = h(system, "GetMappin", &[Value::Ptr((&raw const id).cast())]);
    if !menu_rt::is_a(&pin, "gamemappinsCustomPositionMappin")
        || m::<i32>(&pin, "GetVariant", &[]).ok()? != 21 // gamedataMappinVariant.CustomPositionVariant
        || !m::<bool>(&pin, "IsPlayerTracked", &[]).ok()?
        || !m::<bool>(&pin, "IsActive", &[]).ok()?
        || m::<bool>(&pin, "IsQuestMappin", &[]).ok()?
    {
        return None;
    }
    marker(&pin).filter(|p| p.id == id)
}

// Map pins can have estimated elevation. Display the straight-line distance on the map.
fn distance(pin: Marker, station: Marker) -> Option<f32> {
    let d = (station.pos[0] - pin.pos[0]).hypot(station.pos[1] - pin.pos[1]);
    (d <= MAX_DISTANCE_M).then_some(d)
}

fn on_foot(player: &Handle) -> Result<u64, &'static str> {
    if player.is_null()
        || !cvr_engine::game_build::supported()
        || cvr_rig::vrik::nightcoop::loaded()
        || super::game_paused().ok() != Some(false)
        || boards::in_menu_cached(player).ok() != Some(Some(false))
        || m::<bool>(player, "IsAttached", &[]).ok() != Some(true)
        || m::<bool>(player, "IsDead", &[]).ok() != Some(false)
        || m::<bool>(player, "IsInCombat", &[]).ok() != Some(false)
    {
        return Err(UNAVAILABLE);
    }
    let id = m::<u64>(player, "GetEntityID", &[]).map_err(|_| UNAVAILABLE)?;
    let mount = game_system("GetMountingFacility");
    let board = boards::psm_board(player).map_err(|_| UNAVAILABLE)?;
    if board.is_null() || id == 0 {
        return Err(UNAVAILABLE);
    }
    let field = |name| boards::cached_field("PlayerStateMachine", name).ok();
    let int = |name| boards::get::<i32>(&board, "GetInt", field(name)?).ok();
    let flag = |name| boards::get::<bool>(&board, "GetBool", field(name)?).ok();
    if int("Vehicle") != Some(0)
        || m::<bool>(&mount, "IsMountedToAnything", &[Value::Ptr((&raw const id).cast())]).ok() != Some(false)
        || flag("IsOnGround") != Some(true)
        || !matches!(int("Locomotion"), Some(0 | 1))
    {
        return Err(ON_FOOT);
    }
    if !matches!(int("SceneTier"), Some(0 | 1))
        || !matches!(int("HighLevel"), Some(0 | 1))
        || !matches!(int("Combat"), Some(0 | 2))
        || int("Takedown") != Some(0)
        || int("Swimming") != Some(0)
        || int("IsInWorkspot") != Some(0)
        || flag("IsInLoreAnimationScene") != Some(false)
    {
        return Err(UNAVAILABLE);
    }
    Ok(id)
}

fn station_marker(system: &Handle, data: &Handle) -> Option<Marker> {
    // mappinID is a script property in 2.51. Resolve it via RTTI while data is held.
    let id = rt::field(data, "mappinID")?;
    let ty = type_info(id.ty);
    if ty.name != CName::hashed("gameNewMappinID") || ty.size != 8 || id.ptr.is_null() {
        return None;
    }
    let pin = h(system, "GetMappin", &[Value::Ptr(id.ptr.cast_const())]);
    if !menu_rt::is_a(&pin, "gamemappinsFastTravelMappin")
        || m::<i32>(&pin, "GetVariant", &[]).ok()? != 51 // gamedataMappinVariant.FastTravelVariant
        || !m::<bool>(&pin, "IsActive", &[]).ok()?
        || h(&pin, "GetPointData", &[]).instance != data.instance
    {
        return None;
    }
    marker(&pin)
}

fn available(system: &Handle, point: &Handle, ep1: bool) -> bool {
    m::<bool>(point, "IsValid", &[]).ok() == Some(true)
        && m::<bool>(point, "IsSubway", &[]).ok() == Some(false)
        && m::<bool>(point, "IsAnEP1Node", &[]).is_ok_and(|is_ep1| !is_ep1 || ep1)
        && m::<bool>(point, "ShouldShowMappinOnWorldMap", &[]).ok() == Some(true)
        && m::<bool>(point, "IsResolvable", &[]).ok() == Some(true)
        && m::<bool>(system, "HasFastTravelPoint", &[Value::Handle(point)]).ok() == Some(true)
}

fn resolve(player: &Handle) -> Result<(Destination, Handle, Handle), &'static str> {
    let player_id = on_foot(player)?;
    let container = game_system("GetScriptableSystemsContainer");
    let system = h(&container, "Get", &[cn("FastTravelSystem")]);
    // Respect quest locks. IsFastTravelEnabledOnMap is a separate menu toggle.
    if m::<bool>(&system, "IsFastTravelEnabled", &[]).ok() != Some(true) {
        return Err(UNAVAILABLE);
    }
    let map = game_system("GetMappinSystem");
    let pin = waypoint(&map).ok_or(NO_PIN)?;
    let ep1 = super::requests_handler()
        .ok()
        .and_then(|r| m::<bool>(&r, "IsAdditionalContentEnabled", &[cn("EP1")]).ok())
        == Some(true);
    let mut points: Vec<_> = menu_rt::os(&system, "GetFastTravelPoints", &[])
        .into_iter()
        .filter_map(|point| {
            let station = station_marker(&map, &point)?;
            Some((distance(pin, station)?, station, point))
        })
        .collect();
    points.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.id.cmp(&b.1.id)));
    for (distance, station, point) in points {
        if !available(&system, &point, ep1) {
            continue;
        }
        let record = m::<u64>(&point, "GetPointRecord", &[]).unwrap_or(0);
        let node = m::<u64>(&point, "GetMarkerRef", &[]).unwrap_or(0);
        let name = menu_rt::loc(&menu_rt::s(&point, "GetPointDisplayName", &[]));
        if node != 0 && record != 0 && !name.trim().is_empty() && !name.starts_with("LocKey#") {
            let target = Destination {
                name,
                distance,
                player: player_id,
                pin,
                station,
                record,
                node,
            };
            return Ok((target, system, point));
        }
    }
    Err(NO_STATION)
}

/// Only this plain snapshot can outlive the game-thread call.
pub(super) fn find(player: &Handle) -> Result<Destination, &'static str> {
    resolve(player).map(|(target, _, _)| target)
}

/// Called on explicit confirmation. Success means the game accepted the queue call.
pub(super) fn travel(player: &Handle, target: &Destination) -> Result<(), &'static str> {
    let (current, system, point) = resolve(player)?;
    if &current != target {
        return Err("Waypoint or fast travel point changed");
    }
    // Same request as menu_map::try_fast_travel. No new nodes, quest flags or map toggles.
    let request = lobby_ink::new("PerformFastTravelRequest");
    if request.is_null() {
        return Err(UNAVAILABLE);
    }
    for (field, value) in [("pointData", &point), ("player", player)] {
        menu_main::set_handle_prop(&request, field, value);
        if rt::field(&request, field).is_none_or(|f| f.handle().instance != value.instance) {
            return Err(UNAVAILABLE);
        }
    }
    m::<()>(&system, "QueueRequest", &[Value::Handle(&request)]).map_err(|_| UNAVAILABLE)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn use_horizontal_distance_only_within_the_limit() {
        let pin = Marker {
            id: 1,
            pos: [1.0, 2.0, -123.0],
        };
        let station = Marker {
            id: 2,
            pos: [301.0, 402.0, 88.0],
        };
        assert_eq!(distance(pin, station), Some(500.0));
        for x in [302.0, f32::INFINITY, f32::NAN] {
            assert_eq!(
                distance(
                    pin,
                    Marker {
                        pos: [x, 402.0, 88.0],
                        ..station
                    }
                ),
                None
            );
        }
    }

    #[test]
    fn confirmation_is_bound_to_both_markers_and_the_native_destination() {
        let target = Destination {
            name: "Metro Center".into(),
            distance: 1.0,
            player: 3,
            pin: Marker {
                id: u64::MAX - 1,
                pos: [5.0, 8.0, 1.0],
            },
            station: Marker {
                id: 9,
                pos: [5.0, 9.0, 1.0],
            },
            record: 42,
            node: 77,
        };
        let mut changed = target.clone();
        changed.pin.id -= 1;
        assert_ne!(target, changed);
        changed = target.clone();
        changed.pin.pos[0] += 1.0;
        assert_ne!(target, changed);
        changed = target.clone();
        changed.station.id += 1;
        assert_ne!(target, changed);
        assert_ne!(
            target,
            Destination {
                node: 99,
                ..target.clone()
            }
        );
        assert_ne!(
            target,
            Destination {
                record: 99,
                ..target.clone()
            }
        );
        assert_ne!(
            target,
            Destination {
                player: 99,
                ..target.clone()
            }
        );
    }
}
