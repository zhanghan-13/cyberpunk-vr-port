//! Game-thread queries only. AIScriptUtils.GetWaterLevel reports water over
//! the given point, unlike the player's own IsUnderwater state.
use super::game_system;
use crate::script_call::{self, Value};
use cvr_body::teleport_water::immersion;
use red4ext_abi::{cname::CName, function::property_flags, handle::Handle};

type Point = [f32; 3];

pub(super) fn water_level(point: Point) -> Result<Option<f32>, ()> {
    if !point.iter().all(|v| v.is_finite()) || red4ext_abi::engine::game_instance().is_null() {
        return Err(());
    }
    // NativeDB: AIbehaviorScriptUtils (alias AIScriptUtils), GetWaterLevel
    // (ScriptGameInstance, Vector3, out Float) -> Bool. Never pass an out
    // pointer to a changed signature, e.g. after a game update.
    let f = script_call::static_function("AIbehaviorScriptUtils", "GetWaterLevel").ok_or(())?;
    let args = f.params.as_slice();
    if args.len() != 3 {
        return Err(());
    }
    for (i, name) in ["ScriptGameInstance", "Vector3", "Float"].iter().enumerate() {
        // SAFETY: registered function metadata remains valid for the process.
        let arg = unsafe { args[i].as_ref() }.ok_or(())?;
        // SAFETY: the function owns a property whose type is registered in RTTI.
        let ty = unsafe { arg.ty.as_ref() }.ok_or(())?;
        if script_call::type_info(ty).name != CName::hashed(name) || (arg.flags & property_flags::IS_OUT != 0) != (i == 2) {
            return Err(());
        }
    }
    // SAFETY: the registered return property and its type.
    let ret = unsafe { f.return_type.as_ref().and_then(|r| r.ty.as_ref()) }.ok_or(())?;
    if script_call::type_info(ret).name != CName::hashed("Bool") {
        return Err(());
    }
    let game = script_call::game_instance();
    let mut z = f32::NAN;
    let values = [
        Value::Ptr((&raw const game).cast()),
        Value::Ptr(point.as_ptr().cast()),
        Value::Out((&raw mut z).cast()),
    ];
    // SAFETY: static call on the game thread. Vector3 is three floats (0xC);
    // the game instance, point and out float remain live through the call.
    let wet = unsafe { script_call::invoke::<bool>(core::ptr::null_mut(), f, &values) }.ok_or(())?;
    if wet && !z.is_finite() {
        return Err(());
    }
    Ok(wet.then_some(z))
}

pub(super) fn supported(player: &Handle, from: Point) -> bool {
    !player.is_null()
        && water_level(from).ok().flatten().and_then(|h| immersion(from, h)).is_some()
        && !game_system("GetSpatialQueriesSystem").is_null()
}
