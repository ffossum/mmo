//! Free-cursor action-combat UI plugin split cleanly into screen-space HUD chrome
//! (`hud_frames`) and projected world-space unit bars & popping combat numbers (`floating`).

mod floating;
mod hud_frames;

use bevy::prelude::*;

use crate::characters::CharacterVisualSet;

/// Free-cursor action-combat UI: cursor-hovered unit inspector, Player Unit Frame, Cast Bar,
/// Action Bar (`LMB/1`–`5`), Error Toast, Combat Log, and world-space floating HP/damage UI.
pub struct CombatUiPlugin;

impl Plugin for CombatUiPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(Startup, hud_frames::spawn_combat_ui)
            .add_systems(
                Update,
                (
                    hud_frames::update_hover_frame,
                    hud_frames::update_player_frame,
                    hud_frames::update_cast_bar_and_error,
                    hud_frames::update_action_bar,
                    hud_frames::update_combat_log,
                    floating::sync_floating_hp_bars.after(CharacterVisualSet),
                    floating::spawn_floating_damage_numbers.after(CharacterVisualSet),
                    floating::animate_floating_damage_numbers,
                ),
            );
    }
}
