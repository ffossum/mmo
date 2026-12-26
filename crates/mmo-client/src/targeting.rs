use bevy::prelude::*;
use bevy::window::PrimaryWindow;
use mmo_protocol::{
    ABILITY_COUNT, AbilityId, CastState, CharacterState, CombatCooldowns, CombatVitals,
    CurrentTarget, EntityId, Faction, NetEntityId, SetTargetRequest, TAB_TARGET_MAX_RANGE,
    ToggleAutoAttackRequest, UnitFaction, UseAbilityRequest,
};
use mmo_sim::{CHARACTER_HALF_HEIGHT, TabTargetCandidate, select_next_tab_target};

use crate::camera::OrbitCamera;
use crate::characters::CharacterVisual;
use crate::net::{ClientCombatOutbox, CombatInputSet, LocalPlayerEntity};

const CLICK_MAX_DRAG_PX: f32 = 6.0;
const CLICK_PICK_RADIUS: f32 = 0.72;
const CLICK_MAX_DISTANCE: f32 = 60.0;

#[derive(Resource, Debug, Default)]
struct MouseClickTracker {
    left_start: Option<Vec2>,
    right_start: Option<Vec2>,
}

/// Classic WoW tab-targeting, click-to-target, and action bar (`1`–`5`, `T`, `Esc`) input plugin.
pub struct TargetingAndCombatInputPlugin;

impl Plugin for TargetingAndCombatInputPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<MouseClickTracker>().add_systems(
            Update,
            (handle_click_targeting, handle_combat_hotkeys)
                .chain()
                .in_set(CombatInputSet),
        );
    }
}

type UnitSnapshotItem<'a> = (
    Entity,
    &'a NetEntityId,
    &'a CharacterState,
    &'a UnitFaction,
    &'a CombatVitals,
);

type LocalPlayerCombatItem<'a> = (
    &'a NetEntityId,
    &'a CharacterState,
    Option<&'a UnitFaction>,
    Option<&'a CurrentTarget>,
    Option<&'a CastState>,
    Option<&'a CombatCooldowns>,
);

#[allow(clippy::too_many_arguments)]
fn handle_click_targeting(
    mouse_buttons: Res<ButtonInput<MouseButton>>,
    windows: Query<&Window, With<PrimaryWindow>>,
    cameras: Query<(&Camera, &GlobalTransform), With<OrbitCamera>>,
    local_player: Res<LocalPlayerEntity>,
    visuals: Query<(&CharacterVisual, &Transform)>,
    units: Query<(&NetEntityId, &UnitFaction, &CombatVitals)>,
    mut tracker: ResMut<MouseClickTracker>,
    mut outbox: ResMut<ClientCombatOutbox>,
) {
    let Ok(window) = windows.single() else {
        return;
    };
    let cursor_pos = window.cursor_position();

    if mouse_buttons.just_pressed(MouseButton::Left) {
        tracker.left_start = cursor_pos;
    }
    if mouse_buttons.just_pressed(MouseButton::Right) {
        tracker.right_start = cursor_pos;
    }

    let left_clicked = if mouse_buttons.just_released(MouseButton::Left) {
        let start = tracker.left_start.take();
        match (start, cursor_pos) {
            (Some(s), Some(e)) if s.distance(e) <= CLICK_MAX_DRAG_PX => Some(e),
            _ => None,
        }
    } else {
        None
    };

    let right_clicked = if mouse_buttons.just_released(MouseButton::Right) {
        let start = tracker.right_start.take();
        match (start, cursor_pos) {
            (Some(s), Some(e)) if s.distance(e) <= CLICK_MAX_DRAG_PX => Some(e),
            _ => None,
        }
    } else {
        None
    };

    if left_clicked.is_none() && right_clicked.is_none() {
        return;
    }

    let Ok((camera, cam_tf)) = cameras.single() else {
        return;
    };

    let pick_unit_at = |screen_pos: Vec2| -> Option<(EntityId, Faction, bool)> {
        let ray = camera.viewport_to_world(cam_tf, screen_pos).ok()?;
        let mut best: Option<(f32, EntityId, Faction, bool)> = None;

        for (visual, visual_tf) in &visuals {
            if Some(visual.sim_entity) == local_player.0 {
                continue;
            }
            let Ok((net_id, faction, vitals)) = units.get(visual.sim_entity) else {
                continue;
            };
            if let Some(t) = ray_hits_capsule_approx(ray, visual_tf.translation)
                && t <= CLICK_MAX_DISTANCE
                && best.is_none_or(|b| t < b.0)
            {
                best = Some((t, net_id.0, faction.0, vitals.alive));
            }
        }
        best.map(|(_, id, faction, alive)| (id, faction, alive))
    };

    if let Some(pos) = left_clicked {
        let picked = pick_unit_at(pos).map(|(id, _, _)| id);
        outbox
            .target_requests
            .push(SetTargetRequest { target_id: picked });
    }

    if let Some(pos) = right_clicked
        && let Some((id, faction, alive)) = pick_unit_at(pos)
    {
        outbox.target_requests.push(SetTargetRequest {
            target_id: Some(id),
        });
        if Faction::Player.is_hostile_to(faction) && alive {
            outbox
                .auto_attack_requests
                .push(ToggleAutoAttackRequest { enabled: true });
        }
    }
}

fn ray_hits_capsule_approx(ray: Ray3d, center: Vec3) -> Option<f32> {
    // Check three stacked bounding spheres along the 1.8m capsule for responsive, accurate clicking.
    let offsets = [
        Vec3::new(0.0, -CHARACTER_HALF_HEIGHT * 0.45, 0.0),
        Vec3::ZERO,
        Vec3::new(0.0, CHARACTER_HALF_HEIGHT * 0.45, 0.0),
    ];
    let mut best_t: Option<f32> = None;
    for offset in offsets {
        let sphere_center = center + offset;
        let oc = ray.origin - sphere_center;
        let b = oc.dot(*ray.direction);
        let c = oc.length_squared() - CLICK_PICK_RADIUS * CLICK_PICK_RADIUS;
        let disc = b * b - c;
        if disc < 0.0 {
            continue;
        }
        let t = -b - disc.sqrt();
        if t >= 0.0 && best_t.is_none_or(|prev| t < prev) {
            best_t = Some(t);
        }
    }
    best_t
}

#[allow(clippy::too_many_arguments)]
fn handle_combat_hotkeys(
    keys: Res<ButtonInput<KeyCode>>,
    local_player: Res<LocalPlayerEntity>,
    cameras: Query<&OrbitCamera>,
    local_query: Query<LocalPlayerCombatItem<'_>>,
    all_units: Query<UnitSnapshotItem<'_>>,
    mut outbox: ResMut<ClientCombatOutbox>,
) {
    let Some(local_entity) = local_player.0 else {
        return;
    };
    let Ok((local_net_id, local_state, local_faction, current_target, cast_state, cooldowns)) =
        local_query.get(local_entity)
    else {
        return;
    };

    let viewer_faction = local_faction.map_or(Faction::Player, |f| f.0);
    let viewer_yaw = cameras
        .single()
        .map(|cam| cam.camera_yaw)
        .unwrap_or(local_state.yaw);
    let mut active_target = current_target.and_then(|t| t.0);

    let collect_candidates = || -> Vec<TabTargetCandidate> {
        all_units
            .iter()
            .filter(|(e, _, _, _, _)| *e != local_entity)
            .map(|(_, net_id, state, faction, vitals)| TabTargetCandidate {
                entity_id: net_id.0,
                position: state.position,
                faction: faction.0,
                alive: vitals.alive,
            })
            .collect()
    };

    // Escape: cancel active cast first, otherwise clear current target (Classic WoW).
    if keys.just_pressed(KeyCode::Escape) {
        if cast_state.is_some_and(|c| c.0.is_some()) {
            outbox.cancel_cast = true;
        } else if active_target.is_some() {
            active_target = None;
            outbox
                .target_requests
                .push(SetTargetRequest { target_id: None });
        }
    }

    // Tab: cycle nearest hostile targets in front cone.
    if keys.just_pressed(KeyCode::Tab) {
        let candidates = collect_candidates();
        if let Some(next_id) = select_next_tab_target(
            local_state.position,
            viewer_yaw,
            viewer_faction,
            active_target,
            &candidates,
            TAB_TARGET_MAX_RANGE,
        ) {
            active_target = Some(next_id);
            outbox.target_requests.push(SetTargetRequest {
                target_id: Some(next_id),
            });
        }
    }

    // T: toggle melee auto-attack.
    if keys.just_pressed(KeyCode::KeyT) {
        let currently_on = cooldowns.is_some_and(|cd| cd.auto_attack_active);
        outbox.auto_attack_requests.push(ToggleAutoAttackRequest {
            enabled: !currently_on,
        });
    }

    // Action Bar hotkeys 1..=5.
    const HOTKEYS: [(KeyCode, AbilityId); ABILITY_COUNT] = [
        (KeyCode::Digit1, AbilityId::Strike),
        (KeyCode::Digit2, AbilityId::Fireball),
        (KeyCode::Digit3, AbilityId::Smite),
        (KeyCode::Digit4, AbilityId::LesserHeal),
        (KeyCode::Digit5, AbilityId::ArcaneNova),
    ];

    for (key, ability) in HOTKEYS {
        if !keys.just_pressed(key) {
            continue;
        }
        let spec = ability.spec();
        // Classic WoW QoL: pressing a single-target hostile ability without a living hostile
        // target automatically acquires the closest front hostile target.
        if !spec.is_heal && !spec.is_self_aoe() {
            let has_valid_hostile = active_target.is_some_and(|tid| {
                all_units.iter().any(|(_, id, _, f, v)| {
                    id.0 == tid
                        && id.0 != local_net_id.0
                        && v.alive
                        && viewer_faction.is_hostile_to(f.0)
                })
            });
            if !has_valid_hostile {
                let candidates = collect_candidates();
                if let Some(auto_id) = select_next_tab_target(
                    local_state.position,
                    viewer_yaw,
                    viewer_faction,
                    None,
                    &candidates,
                    TAB_TARGET_MAX_RANGE,
                ) {
                    active_target = Some(auto_id);
                    outbox.target_requests.push(SetTargetRequest {
                        target_id: Some(auto_id),
                    });
                }
            }
        }

        outbox.ability_requests.push(UseAbilityRequest {
            ability,
            target_id: active_target,
        });
    }
}
