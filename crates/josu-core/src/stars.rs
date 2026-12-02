//! osu!'s own star rating (lazer's current algorithm, via `rosu-pp`).

use std::path::Path;

use rosu_pp::model::beatmap::TooSuspicious;

/// Star rating of a map at 1.0x with no mods. `None` if the file can't be read
/// or `rosu-pp` flags it as unsafe to calculate.
///
/// rosu-pp's suspicion check also rejects maps that are merely very dense
/// (over 200 notes in a second or 500 in ten seconds). Those are exactly the
/// hardest mania maps (vibro, extreme rates), and density doesn't make the
/// mania calculation slow, so they are rated anyway. The checks that guard
/// against runaway work (object count, length) still apply.
pub fn osu_stars(path: &Path) -> Option<f64> {
    let map = rosu_pp::Beatmap::from_path(path).ok()?;
    match map.check_suspicion() {
        Ok(()) | Err(TooSuspicious::Density) => {}
        Err(_) => return None,
    }
    Some(rosu_pp::Difficulty::new().calculate(&map).stars())
}
